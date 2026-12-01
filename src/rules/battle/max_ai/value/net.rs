//! The value net's integer inference (plan B4): loads a `.vnet` weights file that
//! `tools/value-net/export.py` wrote, and scores a position's feature vector with integer
//! arithmetic only (int64, rounding shifts, no floats), so x86 and ARM agree bit for bit.
//!
//! The file's layout and the arithmetic are documented in `export.py`; the Python reference
//! (`<name>.ref`) must match [`Net::eval`] exactly. Lab only: the module is compiled for the
//! tests alone, and nothing in the search reads it yet.

use std::path::Path;

use super::features::{self, CELLS};

const MAGIC: &[u8; 8] = b"RZVN1\0\0\0";
/// Activations have this many fraction bits (1.0 is `1 << ACT`).
const ACT: i64 = 14;
const ONE: i64 = 1 << ACT;
/// The float net reads inputs as `q / 127`: the integer inputs are clamped to ±127.
const CLIP: i64 = 127;
/// Output fraction bits: the win logit and the margin are `value * 2^16`.
const OUT_BITS: i64 = 16;
const MAX_FIELDS: usize = 131;
const MAX_GLOB: usize = 71;
const MAX_HIDDEN: usize = 64;
const MAX_GLOB_OUT: usize = 32;
const MAX_MIX: usize = 64;
/// The rollout's four numbers: outcome (1, 0 or −1), own worth, other worth, steps.
const ROLL: usize = 4;
const SIDE: usize = CELLS / 2;

/// A trained net in integers. Built by [`Net::load`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Net {
    /// A hash of the file's bytes: the search salts its table keys with it, so two nets never share entries.
    pub(crate) fingerprint: u64,
    /// The residual net takes the rollout's four numbers as four more globals.
    residual: bool,
    /// Globals in the feature vector (the first `n_base` columns).
    n_base: usize,
    /// Globals the net reads: `n_base`, plus the rollout's four for the residual net.
    n_glob: usize,
    fields: usize,
    occ_field: usize,
    hidden: usize,
    glob_out: usize,
    mix: usize,
    /// Per-layer right shifts: phi, glob, mix, head.
    sh: [i32; 4],
    shift_g: Vec<u8>,
    shift_u: Vec<u8>,
    /// `[hidden][fields]`, and the biases `[row][hidden]` (the row one-hot folded in).
    w_phi: Vec<i16>,
    b_phi: Vec<i64>,
    /// `[glob_out][n_glob]`.
    w_glob: Vec<i16>,
    b_glob: Vec<i64>,
    /// `[mix][2 * hidden + glob_out]`.
    w_mix: Vec<i16>,
    b_mix: Vec<i64>,
    /// `[2][mix]`.
    w_head: Vec<i16>,
    b_head: Vec<i64>,
}

/// FNV-1a over the file's bytes.
fn fnv1a(buf: &[u8]) -> u64 {
    buf.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// A right shift with rounding half up (a left shift for `s <= 0`): the same in
/// `export.py`'s `rshift`.
fn rshift(a: i64, s: i32) -> i64 {
    if s > 0 {
        (a + (1i64 << (s - 1))) >> s
    } else {
        a << (-s)
    }
}

fn clip_input(x: i64, shift: u8) -> i64 {
    (x >> shift).clamp(-CLIP, CLIP)
}

fn clip_act(x: i64) -> i64 {
    x.clamp(0, ONE)
}

fn dot(w: &[i16], x: &[i64]) -> i64 {
    w.iter().zip(x).map(|(&w, &x)| i64::from(w) * x).sum()
}

struct Reader<'a> {
    buf: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.buf.len()).ok_or("the value net file ends early")?;
        let bytes = &self.buf[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b: [u8; 4] = self.take(4)?.try_into().map_err(|_| "u32")?;
        Ok(u32::from_le_bytes(b))
    }

    fn i32(&mut self) -> Result<i32, String> {
        let b: [u8; 4] = self.take(4)?.try_into().map_err(|_| "i32")?;
        Ok(i32::from_le_bytes(b))
    }

    fn i16s(&mut self, n: usize) -> Result<Vec<i16>, String> {
        Ok(self.take(2 * n)?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
    }

    fn i64s(&mut self, n: usize) -> Result<Vec<i64>, String> {
        let bytes = self.take(8 * n)?;
        Ok(bytes
            .chunks_exact(8)
            .map(|c| {
                let mut b = [0u8; 8];
                b.copy_from_slice(c);
                i64::from_le_bytes(b)
            })
            .collect())
    }

    fn u8s(&mut self, n: usize) -> Result<Vec<u8>, String> {
        Ok(self.take(n)?.to_vec())
    }
}

impl Net {
    /// Reads a `.vnet` file and checks its header against the layout `export.py` writes.
    pub(crate) fn load(path: &Path) -> Result<Net, String> {
        let buf = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Net::parse(&buf)
    }

    fn parse(buf: &[u8]) -> Result<Net, String> {
        let mut r = Reader { buf, at: 0 };
        if r.take(8)? != MAGIC {
            return Err("not a value net file (RZVN1)".into());
        }
        let kind = r.u32()?;
        let n_base = r.u32()? as usize;
        let n_glob = r.u32()? as usize;
        let fields = r.u32()? as usize;
        let cells = r.u32()? as usize;
        let occ_field = r.u32()? as usize;
        let hidden = r.u32()? as usize;
        let glob_out = r.u32()? as usize;
        let mix = r.u32()? as usize;
        let n_out = r.u32()? as usize;
        let act = r.u32()? as i64;
        let out_bits = r.u32()? as i64;
        let sh = [r.i32()?, r.i32()?, r.i32()?, r.i32()?];
        let residual = match kind {
            0 => false,
            1 => true,
            _ => return Err(format!("unknown net kind {kind}")),
        };
        let n_glob_expected = n_base + if residual { ROLL } else { 0 };
        let shape_ok = n_glob == n_glob_expected
            && n_glob <= MAX_GLOB
            && cells == CELLS
            && fields <= MAX_FIELDS
            && occ_field < fields
            && (1..=MAX_HIDDEN).contains(&hidden)
            && (1..=MAX_GLOB_OUT).contains(&glob_out)
            && (1..=MAX_MIX).contains(&mix)
            && n_out == 2
            && act == ACT
            && out_bits == OUT_BITS
            && n_base + cells * fields == features::features()
            && sh.iter().all(|s| (-32..=32).contains(s));
        if !shape_ok {
            return Err("the value net file's header does not match this build's layout".into());
        }
        let shift_g = r.u8s(n_glob)?;
        let shift_u = r.u8s(cells * fields)?;
        if shift_g.iter().chain(&shift_u).any(|&s| s > 15) {
            return Err("an input shift above 15".into());
        }
        let w_phi = r.i16s(hidden * fields)?;
        let b_phi = r.i64s(3 * hidden)?;
        let w_glob = r.i16s(glob_out * n_glob)?;
        let b_glob = r.i64s(glob_out)?;
        let w_mix = r.i16s(mix * (2 * hidden + glob_out))?;
        let b_mix = r.i64s(mix)?;
        let w_head = r.i16s(n_out * mix)?;
        let b_head = r.i64s(n_out)?;
        if r.at != buf.len() {
            return Err("the value net file has bytes after its last array".into());
        }
        Ok(Net {
            fingerprint: fnv1a(buf),
            residual,
            n_base,
            n_glob,
            fields,
            occ_field,
            hidden,
            glob_out,
            mix,
            sh,
            shift_g,
            shift_u,
            w_phi,
            b_phi,
            w_glob,
            b_glob,
            w_mix,
            b_mix,
            w_head,
            b_head,
        })
    }

    /// The win logit and the margin of a position at 16 fraction bits. `features` is the
    /// encoder's vector ([`features::features`] numbers, the globals then the cells). `rollout`
    /// is the rollout's `[outcome, own worth, other worth, steps]` for the residual net; the
    /// static net ignores it, and the residual net reads zeros when it is `None`.
    pub(crate) fn eval(&self, features: &[i16], rollout: Option<[i64; ROLL]>) -> (i64, i64) {
        assert_eq!(features.len(), self.n_base + CELLS * self.fields, "a feature vector of the net's width");
        let roll = rollout.unwrap_or([0; ROLL]);
        let mut qg = [0i64; MAX_GLOB];
        for (j, (q, &x)) in qg.iter_mut().zip(&features[..self.n_base]).enumerate() {
            *q = clip_input(i64::from(x), self.shift_g[j]);
        }
        if self.residual {
            let extra = [roll[0] * CLIP, features::lg(roll[1]), features::lg(roll[2]), roll[3].clamp(0, 32767)];
            for (k, x) in extra.into_iter().enumerate() {
                let j = self.n_base + k;
                qg[j] = clip_input(x, self.shift_g[j]);
            }
        }

        // Cells: the phi layer on each occupied cell (an empty cell contributes 0).
        let mut h = [[0i64; MAX_HIDDEN]; CELLS];
        let mut qu = [0i64; MAX_FIELDS];
        for (cell, hc) in h.iter_mut().enumerate() {
            let at = self.n_base + cell * self.fields;
            let cell_raw = &features[at..at + self.fields];
            if cell_raw[self.occ_field] == 0 {
                continue;
            }
            let row = (cell / 6) % 3;
            let shifts = &self.shift_u[cell * self.fields..(cell + 1) * self.fields];
            for ((q, &x), &s) in qu.iter_mut().zip(cell_raw).zip(shifts) {
                *q = clip_input(i64::from(x), s);
            }
            let qf = &qu[..self.fields];
            for (k, out) in hc[..self.hidden].iter_mut().enumerate() {
                let w = &self.w_phi[k * self.fields..(k + 1) * self.fields];
                let acc = self.b_phi[row * self.hidden + k] + dot(w, qf);
                *out = clip_act(rshift(acc, self.sh[0]));
            }
        }

        // Pool each side's cells (sum, then /8), then the globals, then the mix and the head.
        let mut z = [0i64; 2 * MAX_HIDDEN + MAX_GLOB_OUT];
        let side_sum = |cells: &[[i64; MAX_HIDDEN]]| {
            let mut s = [0i64; MAX_HIDDEN];
            for c in cells {
                for (a, &v) in s.iter_mut().zip(c) {
                    *a += v;
                }
            }
            s
        };
        let own = side_sum(&h[..SIDE]);
        let other = side_sum(&h[SIDE..]);
        for (zk, &v) in z[..self.hidden].iter_mut().zip(own.iter()) {
            *zk = clip_act(v >> 3);
        }
        for (zk, &v) in z[self.hidden..2 * self.hidden].iter_mut().zip(other.iter()) {
            *zk = clip_act(v >> 3);
        }
        let g0 = 2 * self.hidden;
        for (j, zj) in z[g0..g0 + self.glob_out].iter_mut().enumerate() {
            let w = &self.w_glob[j * self.n_glob..(j + 1) * self.n_glob];
            *zj = clip_act(rshift(self.b_glob[j] + dot(w, &qg[..self.n_glob]), self.sh[1]));
        }
        let zin = g0 + self.glob_out;
        let mut zm = [0i64; MAX_MIX];
        for (m, out) in zm[..self.mix].iter_mut().enumerate() {
            let w = &self.w_mix[m * zin..(m + 1) * zin];
            *out = clip_act(rshift(self.b_mix[m] + dot(w, &z[..zin]), self.sh[2]));
        }
        let mut out = [0i64; 2];
        for (k, o) in out.iter_mut().enumerate() {
            let w = &self.w_head[k * self.mix..(k + 1) * self.mix];
            *o = rshift(self.b_head[k] + dot(w, &zm[..self.mix]), self.sh[3]);
        }
        (out[0], out[1])
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::*;

    /// The reference file `export.py` writes next to the weights: raw features, rollout numbers
    /// and the integer outputs of held-out positions.
    struct Reference {
        width: usize,
        features: Vec<i16>,
        rollouts: Vec<[i64; ROLL]>,
        outputs: Vec<(i64, i64)>,
    }

    fn read_reference(path: &Path) -> Result<Reference, String> {
        let buf = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut r = Reader { buf: &buf, at: 0 };
        if r.take(8)? != b"RZVNREF1" {
            return Err("not a reference file".into());
        }
        let n = r.u32()? as usize;
        let width = r.u32()? as usize;
        let nroll = r.u32()? as usize;
        let nout = r.u32()? as usize;
        if nroll != ROLL || nout != 2 {
            return Err("the reference's rollout or output count differs".into());
        }
        let (mut features, mut rollouts, mut outputs) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..n {
            features.extend(r.i16s(width)?);
            let roll = r.i64s(ROLL)?;
            rollouts.push([roll[0], roll[1], roll[2], roll[3]]);
            let out = r.i64s(2)?;
            outputs.push((out[0], out[1]));
        }
        Ok(Reference { width, features, rollouts, outputs })
    }

    /// The weights file named by `RAZDOR_VALUE_NET`; its reference is the same path with `.ref`.
    fn weights_from_env() -> Option<PathBuf> {
        std::env::var_os("RAZDOR_VALUE_NET").map(PathBuf::from)
    }

    #[test]
    fn rshift_rounds_half_up_and_shifts_left_for_negative_counts() {
        assert_eq!(rshift(5, 1), 3);
        assert_eq!(rshift(-5, 1), -2);
        assert_eq!(rshift(4, 1), 2);
        assert_eq!(rshift(-4, 1), -2);
        assert_eq!(rshift(3, -2), 12);
    }

    #[test]
    fn a_truncated_or_foreign_file_is_refused() {
        assert!(Net::parse(b"not a net").is_err());
        let mut bytes = MAGIC.to_vec();
        bytes.extend([0u8; 16]);
        assert!(Net::parse(&bytes).is_err());
    }

    /// Rust gives the Python reference's outputs on every reference position, bit for bit.
    /// Ignored unless `RAZDOR_VALUE_NET` names a `.vnet` file (the reference is beside it).
    #[test]
    #[ignore]
    fn net_matches_python() {
        let Some(path) = weights_from_env() else {
            println!("RAZDOR_VALUE_NET is not set: nothing to compare");
            return;
        };
        let net = Net::load(&path).expect("the weights file loads");
        let reference = read_reference(&path.with_extension("ref")).expect("the reference file reads");
        assert_eq!(reference.width, net.n_base + CELLS * net.fields);
        let mut same = 0;
        for (i, (f, (roll, want))) in reference
            .features
            .chunks(reference.width)
            .zip(reference.rollouts.iter().zip(&reference.outputs))
            .enumerate()
        {
            let got = net.eval(f, Some(*roll));
            assert_eq!(got, *want, "reference position {i}");
            same += 1;
        }
        println!("{same} of {} reference positions identical ({})", reference.outputs.len(), path.display());
    }

    /// Microseconds per evaluation on one thread. Ignored unless `RAZDOR_VALUE_NET` is set.
    #[test]
    #[ignore]
    fn net_eval_speed() {
        let Some(path) = weights_from_env() else {
            println!("RAZDOR_VALUE_NET is not set: nothing to time");
            return;
        };
        let net = Net::load(&path).expect("the weights file loads");
        let reference = read_reference(&path.with_extension("ref")).expect("the reference file reads");
        let mut sink = 0i64;
        let mut evals = 0u64;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            for (f, roll) in reference.features.chunks(reference.width).zip(&reference.rollouts) {
                let (a, b) = net.eval(std::hint::black_box(f), Some(*roll));
                sink = sink.wrapping_add(a ^ b);
                evals += 1;
            }
        }
        let us = start.elapsed().as_secs_f64() * 1e6 / evals as f64;
        std::hint::black_box(sink);
        println!(
            "net {} ({}): {us:.2} µs per eval on one thread ({evals} evals)",
            path.display(),
            if net.residual { "R" } else { "S" }
        );
    }
}
