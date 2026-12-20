//! The battle net's evaluation in plain f32 loops: the Rust side of `tools/battle-net/model.py`.
//! `tools/battle-net/export.py` writes the `.bnet` file this loads (format `RZBN1`: the magic and
//! a u32 LE length, a JSON header with the config, the layout and the tensor index, then the f32
//! LE tensors). Lab code: nothing in the game calls it yet, so it is off there.
//!
//! The math is `BattleNet.forward` for one position: each cell's unit fields (scaled and clipped
//! as `data.Corpus.batch` does) and a row one-hot go through phi and a clamp to 0..1 (an empty cell
//! takes the learned `empty`); each side's 18 cells are averaged; the globals go through a linear
//! layer and a clamp; the mix of both, clamped, is z, which feeds the value head. A legal entry's
//! logit is the policy MLP over [its cell's h (or `nocell`), the active unit's h (or `noactive`),
//! its kind's embedding, z].
//!
//! Cost per call (`eval_raw`, one position with its legal list): phi for the occupied cells
//! (about 1.2 M multiply-adds at the r256 size), the mix (0.15 M), and the policy's first layer
//! once per legal entry (about 67 k each, since the parts that do not depend on the entry are
//! computed once). About 8 small allocations. `eval` adds `max_features` and `legal_codes` with
//! the encoding of samples.rs, which the bench does not include.

// Lab code with no caller in the game yet (the search does not read the net; see `value/mod.rs`).
#![allow(dead_code)]

use serde_json::Value;

use crate::rules::battle::value::features::features;
use crate::rules::battle::{Battle, Team};
use crate::rules::recording::stream::MaxCode;
use crate::telemetry::samples::{encode, LEGAL_CAP};

const MAGIC: &[u8; 6] = b"RZBN1\0";
/// Rows of a cell's row one-hot.
const ROWS: usize = 3;
/// Cells per position: 2 sides x 3 rows x 6 columns.
const CELLS: usize = 36;
/// Cells per side.
const SIDE_CELLS: usize = 18;
/// Columns per row of the grid.
const COLS: usize = 6;
/// Kind codes the embedding has (0..8); other codes count as 0, as data.py does.
const KINDS: usize = 9;
/// The most legal entries a position has (samples' LEGAL_CAP).
const LEGAL_MAX: usize = 64;

/// The net's sizes, as the config of the Python model.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Config {
    pub unit: usize,
    pub gdim: usize,
    pub hidden: usize,
    pub glob_out: usize,
    pub mix: usize,
    pub kind_dim: usize,
    pub policy_hidden: usize,
}

/// The net with its weights in row-major f32 vectors (a `[out, in]` matrix is `out` rows of `in`).
pub struct BattleNet {
    cfg: Config,
    /// The raw column of each global, then of each cell field (36 rows of `unit`).
    glob_cols: Vec<usize>,
    cell_cols: Vec<usize>,
    /// The field index of `listed` (occupancy) and of `active` in a cell's unit block.
    occ_field: usize,
    active_field: usize,
    /// Per column (globals, then the cells' fields): the divisor of the input.
    scale: Vec<f32>,
    phi_w: Vec<f32>,
    phi_b: Vec<f32>,
    empty: Vec<f32>,
    glob_w: Vec<f32>,
    glob_b: Vec<f32>,
    mix_w: Vec<f32>,
    mix_b: Vec<f32>,
    value_w: Vec<f32>,
    value_b: f32,
    kind_w: Vec<f32>,
    nocell: Vec<f32>,
    noactive: Vec<f32>,
    /// policy.0: [policy_hidden, 2 * hidden + kind_dim + mix]; policy.2: [policy_hidden] and a bias.
    pol_w: Vec<f32>,
    pol_b: Vec<f32>,
    head_w: Vec<f32>,
    head_b: f32,
    /// One past the largest raw column the net reads.
    cols: usize,
}

fn uint(v: &Value, key: &str) -> Result<usize, String> {
    v.get(key)
        .and_then(Value::as_u64)
        .and_then(|x| usize::try_from(x).ok())
        .ok_or_else(|| format!("the header has no integer {key}"))
}

fn usizes(v: &Value) -> Result<Vec<usize>, String> {
    v.as_array()
        .ok_or_else(|| "the header has no list of integers".to_owned())?
        .iter()
        .map(|x| x.as_u64().and_then(|u| usize::try_from(u).ok()).ok_or_else(|| "a list entry is not an integer".to_owned()))
        .collect()
}

/// One tensor of the file: its shape must be `shape`; the values are read little-endian.
fn tensor(head: &Value, bytes: &[u8], base: usize, name: &str, shape: &[usize]) -> Result<Vec<f32>, String> {
    let t = head["tensors"].get(name).ok_or_else(|| format!("no tensor {name}"))?;
    let got = usizes(&t["shape"])?;
    if got != shape {
        return Err(format!("tensor {name} has shape {got:?}, the config needs {shape:?}"));
    }
    let n: usize = shape.iter().product();
    let (off, nbytes) = (uint(t, "offset")?, uint(t, "bytes")?);
    if nbytes != 4 * n {
        return Err(format!("tensor {name} has {nbytes} bytes, want {}", 4 * n));
    }
    let start = base + off;
    let raw = bytes.get(start..start + nbytes).ok_or_else(|| format!("tensor {name} is cut short"))?;
    Ok(raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn clip(v: f32) -> f32 {
    v.clamp(-1.0, 1.0)
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

impl BattleNet {
    /// The net of a `.bnet` file's bytes. Checks the magic, the header's layout and the shape of
    /// every tensor against the config.
    pub(crate) fn load(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 10 || &bytes[..6] != MAGIC {
            return Err("not an RZBN1 file".to_owned());
        }
        let n = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
        let head_bytes = bytes.get(10..10 + n).ok_or_else(|| "the header is cut short".to_owned())?;
        let head: Value = serde_json::from_slice(head_bytes).map_err(|e| format!("the header: {e}"))?;
        if head["format"].as_str() != Some("RZBN1") {
            return Err("the header's format is not RZBN1".to_owned());
        }
        let base = 10 + n;
        let c = &head["config"];
        let cfg = Config {
            unit: uint(c, "unit")?,
            gdim: uint(c, "gdim")?,
            hidden: uint(c, "hidden")?,
            glob_out: uint(c, "glob_out")?,
            mix: uint(c, "mix")?,
            kind_dim: uint(c, "kind_dim")?,
            policy_hidden: uint(c, "policy_hidden")?,
        };
        let lay = &head["layout"];
        let glob_cols = usizes(&lay["glob_cols"])?;
        if glob_cols.len() != cfg.gdim {
            return Err(format!("{} global columns, the config has {}", glob_cols.len(), cfg.gdim));
        }
        let rows = lay["cell_cols"].as_array().ok_or_else(|| "the header has no cell columns".to_owned())?;
        if rows.len() != CELLS {
            return Err(format!("{} cell rows, want {CELLS}", rows.len()));
        }
        let mut cell_cols = Vec::with_capacity(CELLS * cfg.unit);
        for row in rows {
            let r = usizes(row)?;
            if r.len() != cfg.unit {
                return Err(format!("a cell has {} fields, the config has {}", r.len(), cfg.unit));
            }
            cell_cols.extend(r);
        }
        let (occ_field, active_field) = (uint(lay, "occ_field")?, uint(lay, "active_field")?);
        if occ_field >= cfg.unit || active_field >= cfg.unit {
            return Err("the occ or active field is past the cell's fields".to_owned());
        }
        let cols = glob_cols.iter().chain(&cell_cols).max().map_or(0, |m| m + 1);
        let (h, unit, gdim) = (cfg.hidden, cfg.unit, cfg.gdim);
        let (ko, ph, kd, mix) = (cfg.glob_out, cfg.policy_hidden, cfg.kind_dim, cfg.mix);
        let pd = 2 * h + kd + mix;
        let t = |name: &str, shape: &[usize]| tensor(&head, bytes, base, name, shape);
        Ok(Self {
            scale: t("scale", &[gdim + CELLS * unit])?,
            phi_w: t("phi.weight", &[h, unit + ROWS])?,
            phi_b: t("phi.bias", &[h])?,
            empty: t("empty", &[h])?,
            glob_w: t("glob.weight", &[ko, gdim])?,
            glob_b: t("glob.bias", &[ko])?,
            mix_w: t("mix.weight", &[mix, 2 * h + ko])?,
            mix_b: t("mix.bias", &[mix])?,
            value_w: t("value.weight", &[1, mix])?,
            value_b: t("value.bias", &[1])?[0],
            kind_w: t("kind.weight", &[KINDS, kd])?,
            nocell: t("nocell", &[h])?,
            noactive: t("noactive", &[h])?,
            pol_w: t("policy.0.weight", &[ph, pd])?,
            pol_b: t("policy.0.bias", &[ph])?,
            head_w: t("policy.2.weight", &[1, ph])?,
            head_b: t("policy.2.bias", &[1])?[0],
            cfg,
            glob_cols,
            cell_cols,
            occ_field,
            active_field,
            cols,
        })
    }

    /// The net's value logit and the policy logits of the first `n_legal` entries (the entries
    /// past n_legal are the Python side's -1e4 and are not returned), for a raw feature vector
    /// in the export's layout and the legal list as (kind, cell, fighter) rows.
    pub(crate) fn eval_raw(&self, feat: &[i16], legal: &[[u8; 3]], n_legal: usize) -> (f32, Vec<f32>) {
        assert!(feat.len() >= self.cols, "the features are {} numbers, the net reads {}", feat.len(), self.cols);
        let cfg = &self.cfg;
        let (h, unit, kd, mix, ph, gdim) = (cfg.hidden, cfg.unit, cfg.kind_dim, cfg.mix, cfg.policy_hidden, cfg.gdim);
        let pd = 2 * h + kd + mix;

        // The globals, each divided by its scale and clipped.
        let g: Vec<f32> = self.glob_cols.iter().zip(&self.scale).map(|(&col, &s)| clip(f32::from(feat[col]) / s)).collect();

        // Each cell's h: phi of its scaled fields and row one-hot, clamped, for an occupied cell;
        // the learned `empty` for the others.
        let mut hs = vec![0f32; CELLS * h];
        let mut x = vec![0f32; unit + ROWS];
        for (cell, out) in hs.chunks_exact_mut(h).enumerate() {
            let raw = &self.cell_cols[cell * unit..(cell + 1) * unit];
            if feat[raw[self.occ_field]] == 0 {
                out.copy_from_slice(&self.empty);
                continue;
            }
            let scale = &self.scale[cfg.gdim + cell * unit..][..unit];
            for ((xj, &col), &s) in x.iter_mut().zip(raw).zip(scale) {
                *xj = clip(f32::from(feat[col]) / s);
            }
            x[unit..].fill(0.0);
            x[unit + (cell / COLS) % ROWS] = 1.0;
            let stride = unit + ROWS;
            for (k, o) in out.iter_mut().enumerate() {
                *o = clamp01(dot(&self.phi_w[k * stride..(k + 1) * stride], &x) + self.phi_b[k]);
            }
        }

        // Each side's mean h, and the globals' clamped linear layer: the mix's input.
        let mut mixin = vec![0f32; 2 * h + cfg.glob_out];
        for (cell, cell_h) in hs.chunks_exact(h).enumerate() {
            let side = &mut mixin[if cell < SIDE_CELLS { 0 } else { h }..][..h];
            for (s, &v) in side.iter_mut().zip(cell_h) {
                *s += v;
            }
        }
        for v in &mut mixin[..2 * h] {
            *v /= SIDE_CELLS as f32;
        }
        for (k, o) in mixin[2 * h..].iter_mut().enumerate() {
            *o = clamp01(dot(&self.glob_w[k * gdim..(k + 1) * gdim], &g) + self.glob_b[k]);
        }
        let z: Vec<f32> = (0..mix)
            .map(|k| clamp01(dot(&self.mix_w[k * (2 * h + cfg.glob_out)..(k + 1) * (2 * h + cfg.glob_out)], &mixin) + self.mix_b[k]))
            .collect();
        let value = dot(&self.value_w, &z) + self.value_b;

        // The acting unit: the first own cell whose `active` is set.
        let active = self.cell_cols[..SIDE_CELLS * unit]
            .chunks_exact(unit)
            .position(|raw| feat[raw[self.active_field]] != 0);
        let ha: &[f32] = match active {
            Some(a) => &hs[a * h..(a + 1) * h],
            None => &self.noactive,
        };

        // The policy's first layer without the per-entry parts: the active unit's h and z.
        let base: Vec<f32> = (0..ph)
            .map(|k| {
                let w = &self.pol_w[k * pd..(k + 1) * pd];
                self.pol_b[k] + dot(&w[h..2 * h], ha) + dot(&w[2 * h + kd..], &z)
            })
            .collect();

        let n = n_legal.min(LEGAL_MAX).min(legal.len());
        let mut logits = Vec::with_capacity(n);
        let mut pre = vec![0f32; ph];
        for entry in &legal[..n] {
            let kind = usize::from(entry[0]);
            let kind = if kind < KINDS { kind } else { 0 };
            let cell = usize::from(entry[1]);
            let hc: &[f32] = if cell < CELLS { &hs[cell * h..(cell + 1) * h] } else { &self.nocell };
            let ke = &self.kind_w[kind * kd..(kind + 1) * kd];
            for (k, p) in pre.iter_mut().enumerate() {
                let w = &self.pol_w[k * pd..(k + 1) * pd];
                *p = (base[k] + dot(&w[..h], hc) + dot(&w[2 * h..2 * h + kd], ke)).max(0.0);
            }
            logits.push(self.head_b + dot(&self.head_w, &pre));
        }
        (value, logits)
    }

    /// The net on the battle as the search sees it, for `side` (the side to move): the features
    /// of [`Battle::max_features`], and the legal decisions of the active unit (none when the
    /// active unit is not on `side`), encoded as samples.rs does, at most [`LEGAL_CAP`].
    pub(crate) fn eval(&self, b: &Battle, side: Team) -> (f32, Vec<(MaxCode, f32)>) {
        let mut feat = vec![0i16; features()];
        let _ = b.max_features(side, &mut feat);
        let (codes, legal) = match b.active().filter(|&i| b.fighters[i].team == side) {
            Some(id) => {
                let codes = b.legal_codes(id);
                let legal = encode(b, id, &codes);
                (codes, legal)
            }
            None => (Vec::new(), Vec::new()),
        };
        let n = codes.len().min(LEGAL_CAP);
        let (value, logits) = self.eval_raw(&feat, &legal, n);
        (value, codes.into_iter().zip(logits).collect())
    }

    /// The win logit alone, for `side` (the side to move), with no legal list: the leaf
    /// score of the search (`MaxBudget::net_leaf`). Same features as [`BattleNet::eval`].
    pub(crate) fn value(&self, b: &Battle, side: Team) -> f32 {
        let mut feat = vec![0i16; features()];
        let _ = b.max_features(side, &mut feat);
        self.eval_raw(&feat, &[], 0).0
    }
}

// Razdor lab code: a net is compared and shown by identity, so `MaxBudget` (which holds a
// `&'static BattleNet` and derives `Eq`) keeps its derives. The weights are never printed.
impl PartialEq for BattleNet {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for BattleNet {}

impl std::fmt::Debug for BattleNet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BattleNet")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::rules::battle::value::features::schema;
    use crate::rules::content::Content;

    /// The `.bnet` and the `.ref.npz` bytes at the prefix of RAZDOR_BNET_REF, or None (skip).
    fn fixture() -> Option<(Vec<u8>, Vec<u8>)> {
        let prefix = std::env::var("RAZDOR_BNET_REF").ok()?;
        let bnet = std::fs::read(format!("{prefix}.bnet")).expect("RAZDOR_BNET_REF: the .bnet file");
        let npz = std::fs::read(format!("{prefix}.ref.npz")).expect("RAZDOR_BNET_REF: the .ref.npz file");
        Some((bnet, npz))
    }

    fn u16_at(b: &[u8], p: usize) -> usize {
        usize::from(u16::from_le_bytes([b[p], b[p + 1]]))
    }

    fn u32_at(b: &[u8], p: usize) -> usize {
        u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as usize
    }

    /// One array of a `.npy` file: its dtype string and shape, and its raw little-endian bytes.
    struct Npy<'a> {
        descr: String,
        shape: Vec<usize>,
        data: &'a [u8],
    }

    fn parse_npy(b: &[u8]) -> Npy<'_> {
        assert!(b.len() >= 10 && &b[..6] == b"\x93NUMPY", "not an .npy array");
        let (hl, start) = if b[6] == 1 { (u16_at(b, 8), 10) } else { (u32_at(b, 8), 12) };
        let hdr = std::str::from_utf8(&b[start..start + hl]).expect("the .npy header is text");
        assert!(!hdr.contains("'fortran_order': True"), "a Fortran-ordered array");
        let between = |open: &str, close: &str| {
            let s = hdr.split_once(open).expect("the .npy header field").1;
            s.split_once(close).expect("the .npy header field's end").0.to_owned()
        };
        let descr = between("'descr': '", "'");
        let shape = between("'shape': (", ")")
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().parse::<usize>().expect("a shape dimension"))
            .collect();
        Npy { descr, shape, data: &b[start + hl..] }
    }

    /// The member `name` of a `.npz` (a zip of stored `.npy` entries, as np.savez writes it).
    fn npz_member<'a>(z: &'a [u8], name: &str) -> Npy<'a> {
        let mut p = 0;
        while p + 30 <= z.len() && u32_at(z, p) == 0x0403_4b50 {
            let flags = u16_at(z, p + 6);
            assert_eq!(u16_at(z, p + 8), 0, "the .npz is compressed");
            assert_eq!(flags & 8, 0, "the .npz uses data descriptors");
            let (nlen, xlen) = (u16_at(z, p + 26), u16_at(z, p + 28));
            let entry = std::str::from_utf8(&z[p + 30..p + 30 + nlen]).expect("a member name");
            let data_start = p + 30 + nlen + xlen;
            // numpy writes zip64 local headers: the sizes are in the extra field (id 1), after
            // the uncompressed size, when the 32-bit fields hold 0xFFFFFFFF.
            let csize = if u32_at(z, p + 18) == 0xFFFF_FFFF {
                let extra = &z[p + 30 + nlen..data_start];
                let mut q = 0;
                while q + 4 <= extra.len() && u16_at(extra, q) != 1 {
                    q += 4 + u16_at(extra, q + 2);
                }
                assert!(q + 20 <= extra.len(), "a zip64 member without its extra field");
                let mut b8 = [0u8; 8];
                b8.copy_from_slice(&extra[q + 12..q + 20]);
                usize::try_from(u64::from_le_bytes(b8)).expect("a member size")
            } else {
                u32_at(z, p + 18)
            };
            if entry == format!("{name}.npy") {
                return parse_npy(&z[data_start..data_start + csize]);
            }
            p = data_start + csize;
        }
        panic!("the .npz has no member {name}");
    }

    fn le_i16(a: &Npy) -> Vec<i16> {
        assert_eq!(a.descr, "<i2");
        a.data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
    }

    fn le_i64(a: &Npy) -> Vec<i64> {
        assert_eq!(a.descr, "<i8");
        a.data.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().expect("8 bytes"))).collect()
    }

    fn le_f32(a: &Npy) -> Vec<f32> {
        assert_eq!(a.descr, "<f4");
        a.data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    }

    #[test]
    fn bnet_matches_python() {
        let Some((bnet, npz)) = fixture() else {
            eprintln!("bnet_matches_python: RAZDOR_BNET_REF is unset, skipped");
            return;
        };
        let net = BattleNet::load(&bnet).expect("the .bnet loads");
        let feat = le_i16(&npz_member(&npz, "feat"));
        let legal_a = npz_member(&npz, "legal");
        assert_eq!(legal_a.descr, "|u1");
        let legal_raw = legal_a.data;
        let n_legal = le_i64(&npz_member(&npz, "n_legal"));
        let value = le_f32(&npz_member(&npz, "value"));
        let logits = le_f32(&npz_member(&npz, "logits"));
        let rows = n_legal.len();
        assert!(rows > 0 && value.len() == rows, "the reference has {rows} rows");
        let width = feat.len() / rows;
        assert_eq!(logits.len(), rows * LEGAL_MAX);
        let mut max_diff = 0f32;
        for (i, ((&py_value, &n), py_logits)) in value.iter().zip(&n_legal).zip(logits.chunks_exact(LEGAL_MAX)).enumerate() {
            let legal: Vec<[u8; 3]> = legal_raw[i * LEGAL_MAX * 3..(i + 1) * LEGAL_MAX * 3]
                .chunks_exact(3)
                .map(|c| [c[0], c[1], c[2]])
                .collect();
            let n = usize::try_from(n).expect("n_legal");
            let (v, out) = net.eval_raw(&feat[i * width..(i + 1) * width], &legal, n);
            assert_eq!(out.len(), n, "row {i}");
            max_diff = max_diff.max((v - py_value).abs());
            for (r, p) in out.iter().zip(py_logits) {
                max_diff = max_diff.max((r - p).abs());
            }
        }
        eprintln!("bnet_matches_python: {rows} rows, max |rust - python| = {max_diff:e}");
        assert!(max_diff < 1e-4, "max |rust - python| = {max_diff:e}");
    }

    #[test]
    fn bnet_layout_matches_schema() {
        let Some((bnet, _)) = fixture() else {
            eprintln!("bnet_layout_matches_schema: RAZDOR_BNET_REF is unset, skipped");
            return;
        };
        let net = BattleNet::load(&bnet).expect("the .bnet loads");
        let n = u32_at(&bnet, 6);
        let head: Value = serde_json::from_slice(&bnet[10..10 + n]).expect("the header");
        let lay = &head["layout"];
        let names = &schema().names;
        assert!(net.cols <= features(), "the net reads {} columns, the schema has {}", net.cols, features());
        let glob_names: Vec<String> = serde_json::from_value(lay["glob_names"].clone()).expect("glob names");
        let fields: Vec<String> = serde_json::from_value(lay["fields"].clone()).expect("fields");
        for (j, &col) in net.glob_cols.iter().enumerate() {
            assert_eq!(names[col], glob_names[j], "global {j}");
        }
        let rows = ["front", "back", "reserve"];
        for (cell, cols) in net.cell_cols.chunks_exact(fields.len()).enumerate() {
            let (side, r, c) = (if cell < SIDE_CELLS { "own" } else { "other" }, (cell % SIDE_CELLS) / COLS, cell % COLS);
            for (f, &col) in cols.iter().enumerate() {
                let want = format!("{side}.{}.c{c}.{}", rows[r], fields[f]);
                assert_eq!(names[col], want, "cell {cell} field {f}");
            }
        }
        assert_eq!(fields[net.occ_field], "listed");
        assert_eq!(fields[net.active_field], "active");
    }

    #[test]
    fn bnet_eval_runs_on_a_battle() {
        let Some((bnet, _)) = fixture() else {
            eprintln!("bnet_eval_runs_on_a_battle: RAZDOR_BNET_REF is unset, skipped");
            return;
        };
        let net = BattleNet::load(&bnet).expect("the .bnet loads");
        let b = Battle::new(Arc::new(Content::builtin()), &[], &[], Team::Player);
        let (value, legal) = net.eval(&b, Team::Player);
        assert!(value.is_finite());
        assert!(legal.len() <= LEGAL_CAP);
        assert!(legal.iter().all(|(_, l)| l.is_finite()));
    }

    /// A timing, not a check: `cargo test --profile fasttest --lib value::bnet::tests::bnet_bench -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bnet_bench() {
        let Some((bnet, npz)) = fixture() else {
            eprintln!("bnet_bench: RAZDOR_BNET_REF is unset");
            return;
        };
        let net = BattleNet::load(&bnet).expect("the .bnet loads");
        let feat = le_i16(&npz_member(&npz, "feat"));
        let legal_raw = npz_member(&npz, "legal").data;
        let n_legal = le_i64(&npz_member(&npz, "n_legal"));
        let width = feat.len() / n_legal.len();
        let legal: Vec<Vec<[u8; 3]>> = (0..n_legal.len())
            .map(|i| legal_raw[i * LEGAL_MAX * 3..(i + 1) * LEGAL_MAX * 3].chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
            .collect();
        let reps = 20;
        let start = std::time::Instant::now();
        let mut sink = 0f32;
        for _ in 0..reps {
            for (i, l) in legal.iter().enumerate() {
                let (v, _) = net.eval_raw(&feat[i * width..(i + 1) * width], l, n_legal[i] as usize);
                sink += v;
            }
        }
        let per = start.elapsed().as_secs_f64() / (reps * legal.len()) as f64;
        eprintln!("bnet_bench: {:.1} us per position (eval_raw), checksum {sink}", per * 1e6);
    }
}
