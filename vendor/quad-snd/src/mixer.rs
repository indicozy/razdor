use crate::{AudioContext, PlaySoundParams};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc;

enum AudioMessage {
    AddSound(u32, Samples),
    Play(u32, u32, bool, f32),
    Stop(u32),
    StopAll(u32),
    SetVolume(u32, f32),
    SetVolumeAll(u32, f32),
    Delete(u32),
}

/// A sound's samples as they are kept. A 16-bit source at 44100 Hz keeps its i16 values (half the
/// bytes of stereo f32, a quarter for mono); the mixer turns them to f32 as it mixes, the way audrey
/// does for `samples::<f32>()`. Any other source is `F32`, stereo, as it always was.
///
/// The values are in a `Vec` inside the `Arc`, not an `Arc<[T]>`: making a slice copies the samples.
#[derive(Clone, Debug)]
pub enum Samples {
    /// Interleaved stereo values.
    Stereo16(Arc<Vec<i16>>),
    /// One value per frame, played on both channels (a mono source, or stereo with equal channels).
    Mono16(Arc<Vec<i16>>),
    /// Interleaved stereo values.
    F32(Arc<Vec<f32>>),
}

impl Samples {
    /// The stereo values in the sound: two per frame, the count the mixer's positions use.
    fn values(&self) -> usize {
        match self {
            Samples::Stereo16(v) => v.len(),
            Samples::Mono16(v) => 2 * v.len(),
            Samples::F32(v) => v.len(),
        }
    }

    /// The bytes the sound's samples take in memory.
    fn bytes(&self) -> usize {
        match self {
            Samples::Stereo16(v) | Samples::Mono16(v) => 2 * v.len(),
            Samples::F32(v) => 4 * v.len(),
        }
    }

    /// Adds `out.len()` stereo values from position `from` on to `out`, times `volume`.
    fn add_to(&self, from: usize, out: &mut [f32], volume: f32) {
        // i16 to f32 is `s as f32 / 32768.0`: the dasp_sample conversion audrey uses, so the bits match.
        match self {
            Samples::Stereo16(v) => {
                for (b, s) in out.iter_mut().zip(&v[from..]) {
                    *b += (*s as f32 / 32768.0) * volume;
                }
            }
            Samples::Mono16(v) => {
                let values = v[from / 2..].iter().flat_map(|&s| [s, s]).skip(from % 2);
                for (b, s) in out.iter_mut().zip(values) {
                    *b += (s as f32 / 32768.0) * volume;
                }
            }
            Samples::F32(v) => {
                for (b, s) in out.iter_mut().zip(&v[from..]) {
                    *b += s * volume;
                }
            }
        }
    }
}

#[derive(Debug)]
pub struct SoundState {
    sound_id: u32,
    play_id: u32,
    /// The next stereo value to play.
    sample: usize,
    data: Samples,
    looped: bool,
    volume: f32,
}

impl SoundState {
    /// Adds the sound's next values to `buffer`, and returns how many values of `buffer` it did
    /// not fill (0 while it plays on). A loop that ends inside the buffer goes back to the start.
    /// The part after the loop is added from the start of `buffer`, not after the part already
    /// mixed: that is how it has always been.
    fn mix_into(&mut self, buffer: &mut [f32]) -> usize {
        let total = self.data.values();
        let mut remainder = buffer.len();

        loop {
            let n = remainder.min(total.saturating_sub(self.sample));
            self.data.add_to(self.sample, &mut buffer[..n], self.volume);

            self.sample += remainder;
            remainder -= n;

            if remainder > 0 && self.looped {
                self.sample = 0;
                continue;
            }

            return remainder;
        }
    }
}

pub struct Mixer {
    rx: mpsc::Receiver<AudioMessage>,
    sounds: HashMap<u32, Samples>,
    mixer_state: Vec<SoundState>,
}

pub struct MixerBuilder {
    rx: mpsc::Receiver<AudioMessage>,
}

pub struct MixerControl {
    tx: mpsc::Sender<AudioMessage>,
    sound_id: Cell<u32>,
    play_id: Cell<u32>,
}

pub struct Playback {
    play_id: u32,
}

impl Playback {
    pub fn stop(self, ctx: &AudioContext) {
        ctx.mixer_ctrl.send(AudioMessage::Stop(self.play_id));
    }

    pub fn set_volume(&self, ctx: &AudioContext, volume: f32) {
        ctx.mixer_ctrl
            .send(AudioMessage::SetVolume(self.play_id, volume));
    }
}

impl MixerControl {
    pub fn load(&self, data: &[u8]) -> u32 {
        let sound_id = self.sound_id.get();

        // A sample set from `with_decoded` on this thread is used; its bytes are not read.
        let samples = match PREDECODED.with(|p| p.borrow_mut().take()) {
            Some(samples) => samples,
            None => load_samples(data).unwrap(),
        };

        self.tx
            .send(crate::mixer::AudioMessage::AddSound(sound_id, samples))
            .unwrap_or_else(|_| println!("Audio thread died"));
        self.sound_id.set(sound_id + 1);

        sound_id
    }

    pub fn play(&self, sound_id: u32, params: PlaySoundParams) -> Playback {
        let play_id = self.play_id.get();

        self.send(AudioMessage::Play(
            sound_id,
            play_id,
            params.looped,
            params.volume,
        ));

        self.play_id.set(play_id + 1);

        Playback { play_id }
    }

    pub fn stop(&self, play_id: u32) {
        self.send(AudioMessage::Stop(play_id));
    }

    pub fn stop_all(&self, sound_id: u32) {
        self.send(AudioMessage::StopAll(sound_id));
    }

    pub fn set_volume_all(&self, sound_id: u32, volume: f32) {
        self.send(AudioMessage::SetVolumeAll(sound_id, volume));
    }

    pub fn delete(&self, sound_id: u32) {
        self.send(AudioMessage::Delete(sound_id));
    }

    fn send(&self, message: AudioMessage) {
        self.tx
            .send(message)
            .unwrap_or_else(|_| println!("Audio thread died"))
    }
}

impl MixerBuilder {
    pub fn build(self) -> Mixer {
        Mixer {
            rx: self.rx,
            sounds: HashMap::new(),
            mixer_state: vec![],
        }
    }
}

impl Mixer {
    pub fn new() -> (MixerBuilder, MixerControl) {
        let (tx, rx) = mpsc::channel();

        (
            MixerBuilder { rx },
            MixerControl {
                tx,
                sound_id: Cell::new(0),
                play_id: Cell::new(0),
            },
        )
    }

    pub fn fill_audio_buffer(&mut self, buffer: &mut [f32], frames: usize) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                AudioMessage::AddSound(id, data) => {
                    self.sounds.insert(id, data);
                }
                AudioMessage::Play(sound_id, play_id, looped, volume) => {
                    if let Some(data) = self.sounds.get(&sound_id) {
                        self.mixer_state.push(SoundState {
                            sound_id,
                            play_id,
                            sample: 0,
                            data: data.clone(),
                            looped,
                            volume,
                        });
                    }
                }
                AudioMessage::Stop(play_id) => {
                    if let Some(i) = self.mixer_state.iter().position(|s| s.play_id == play_id) {
                        self.mixer_state.swap_remove(i);
                    }
                }
                AudioMessage::StopAll(sound_id) => {
                    for i in (0..self.mixer_state.len()).rev() {
                        if self.mixer_state[i].sound_id == sound_id {
                            self.mixer_state.swap_remove(i);
                        }
                    }
                }
                AudioMessage::SetVolume(play_id, volume) => {
                    if let Some(sound) = self.mixer_state.iter_mut().find(|s| s.play_id == play_id)
                    {
                        sound.volume = volume;
                    }
                }
                AudioMessage::SetVolumeAll(sound_id, volume) => {
                    for sound in self
                        .mixer_state
                        .iter_mut()
                        .filter(|s| s.sound_id == sound_id)
                    {
                        sound.volume = volume;
                    }
                }
                AudioMessage::Delete(sound_id) => {
                    for i in (0..self.mixer_state.len()).rev() {
                        if self.mixer_state[i].sound_id == sound_id {
                            self.mixer_state.swap_remove(i);
                        }
                    }
                    self.sounds.remove(&sound_id);
                }
            }
        }

        // zeroize the buffer
        buffer.fill(0.0);

        // Note: Doing manual iteration so we can remove sounds that finished playing
        let mut i = 0;

        while let Some(sound) = self.mixer_state.get_mut(i) {
            if sound.mix_into(buffer) > 0 {
                self.mixer_state.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }
}

thread_local! {
    /// The samples of `with_decoded`, for the next `MixerControl::load` on this thread.
    static PREDECODED: RefCell<Option<Samples>> = const { RefCell::new(None) };
}

/// Samples decoded by [`decode`], `Send`, so a worker thread can decode and the UI thread load.
pub struct Decoded(Samples);

impl Decoded {
    /// The sound's stereo frames.
    pub fn frames(&self) -> usize {
        self.0.values() / 2
    }

    /// The bytes the sound's samples take in memory.
    pub fn bytes(&self) -> usize {
        self.0.bytes()
    }
}

/// Decodes sound bytes into the form [`load_samples`] keeps. Panics on bad data from the
/// decoder: the caller catches them.
pub fn decode(bytes: &[u8]) -> Result<Decoded, ()> {
    Ok(Decoded(load_samples(bytes)?))
}

/// The samples of `bytes`: a 16-bit WAV at 44100 Hz as its i16 values, anything else as
/// [`load_samples_from_file`] reads it (stereo f32).
fn load_samples(bytes: &[u8]) -> Result<Samples, ()> {
    match wav16_at_output_rate(bytes) {
        Some(samples) => Ok(samples),
        None => Ok(Samples::F32(Arc::new(load_samples_from_file(bytes)?))),
    }
}

/// A 16-bit WAV with one or two channels at 44100 Hz, as its i16 values: stereo, or one value per
/// frame when both channels are equal. `None` for any other file, which is read as before.
fn wav16_at_output_rate(bytes: &[u8]) -> Option<Samples> {
    use audrey::hound::{SampleFormat, WavReader};

    let mut reader = WavReader::new(std::io::Cursor::new(bytes)).ok()?;
    let spec = reader.spec();
    let is_16_bit_int = spec.sample_format == SampleFormat::Int && spec.bits_per_sample == 16;
    if !is_16_bit_int || spec.sample_rate != 44100 || !matches!(spec.channels, 1 | 2) {
        return None;
    }

    let mut values = Vec::with_capacity(reader.len() as usize);
    for sample in reader.samples::<i16>() {
        values.push(sample.ok()?);
    }

    if spec.channels == 1 {
        return Some(Samples::Mono16(Arc::new(values)));
    }
    // An odd count has no frame to pair up: it stays stereo, as it is.
    if values.len() % 2 == 0 && values.chunks_exact(2).all(|f| f[0] == f[1]) {
        // The left channel moves to the front in place, so no second copy is made.
        let frames = values.len() / 2;
        for i in 0..frames {
            values[i] = values[2 * i];
        }
        values.truncate(frames);
        return Some(Samples::Mono16(Arc::new(values)));
    }
    Some(Samples::Stereo16(Arc::new(values)))
}

/// Runs `f`, and the next `MixerControl::load` on this thread inside it takes `d` instead of
/// its bytes. Needed because macroquad's audio context is private and only loads from bytes.
/// The slot is cleared when `f` returns or panics.
pub fn with_decoded<R>(d: Decoded, f: impl FnOnce() -> R) -> R {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            PREDECODED.with(|p| p.borrow_mut().take());
        }
    }
    PREDECODED.with(|p| *p.borrow_mut() = Some(d.0));
    let _clear = Clear;
    f()
}

/// Parse ogg/wav/etc and get  resampled to 44100, 2 channel data
pub fn load_samples_from_file(bytes: &[u8]) -> Result<Vec<f32>, ()> {
    let mut audio_stream = {
        let file = std::io::Cursor::new(bytes);
        audrey::Reader::new(file).unwrap()
    };

    let description = audio_stream.description();
    let channels_count = description.channel_count();
    assert!(channels_count == 1 || channels_count == 2);

    let mut frames: Vec<f32> = Vec::with_capacity(4096);
    let mut samples_iterator = audio_stream
        .samples::<f32>()
        .map(std::result::Result::unwrap);

    // audrey's frame docs: "TODO: Should consider changing this behaviour to check the audio file's actual number of channels and automatically convert to F's number of channels while reading".
    // lets fix this TODO here
    if channels_count == 1 {
        frames.extend(samples_iterator.flat_map(|sample| [sample, sample]));
    } else if channels_count == 2 {
        frames.extend(samples_iterator);
    }

    let sample_rate = description.sample_rate();

    // stupid nearest-neighbor resampler
    if sample_rate != 44100 {
        let mut new_length = ((44100 as f32 / sample_rate as f32) * frames.len() as f32) as usize;

        // `new_length` must be an even number
        new_length -= new_length % 2;

        let mut resampled = vec![0.0; new_length];

        for (n, sample) in resampled.chunks_exact_mut(2).enumerate() {
            let ix = 2 * ((n as f32 / new_length as f32) * frames.len() as f32) as usize;
            sample[0] = frames[ix];
            sample[1] = frames[ix + 1];
        }
        return Ok(resampled);
    }

    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16-bit PCM WAV file with `channels` channels at `rate` Hz; `samples` are interleaved.
    fn wav(channels: u16, rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + data_len).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(channels.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * channels as u32 * 2).to_le_bytes());
        b.extend((channels * 2).to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data_len.to_le_bytes());
        for s in samples {
            b.extend(s.to_le_bytes());
        }
        b
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    /// The samples the mixer stored for `id` (the mixer drains its queue first), as stereo f32.
    fn stored(mixer: &mut Mixer, id: u32) -> Vec<f32> {
        mixer.fill_audio_buffer(&mut [], 0);
        let mut out = vec![0.0; mixer.sounds[&id].values()];
        mixer.sounds[&id].add_to(0, &mut out, 1.0);
        out
    }

    #[test]
    fn decode_makes_stereo_samples_from_mono() {
        let d = decode(&wav(1, 44100, &[16384, -16384, 0])).ok().unwrap();
        assert!(matches!(d.0, Samples::Mono16(ref v) if **v == [16384, -16384, 0]));
        let (builder, ctrl) = Mixer::new();
        let mut mixer = builder.build();
        let id = ctrl.load(&wav(1, 44100, &[16384, -16384, 0]));
        assert!(close(&stored(&mut mixer, id), &[0.5, 0.5, -0.5, -0.5, 0.0, 0.0]));
    }

    #[test]
    fn a_load_inside_with_decoded_takes_the_slot_and_ignores_its_bytes() {
        let (builder, ctrl) = Mixer::new();
        let mut mixer = builder.build();
        let d = decode(&wav(1, 44100, &[16384, 0])).ok().unwrap();
        let id = with_decoded(d, || ctrl.load(b"junk, not read"));
        assert!(close(&stored(&mut mixer, id), &[0.5, 0.5, 0.0, 0.0]));
        // After it, the slot is empty: a load reads its bytes.
        let id = ctrl.load(&wav(1, 44100, &[-16384]));
        assert!(close(&stored(&mut mixer, id), &[-0.5, -0.5]));
    }

    #[test]
    fn the_slot_is_empty_after_a_panic_inside_with_decoded() {
        let d = decode(&wav(1, 44100, &[16384])).ok().unwrap();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| with_decoded(d, || panic!("boom"))));
        assert!(r.is_err());
        assert!(PREDECODED.with(|p| p.borrow().is_none()));
        let (builder, ctrl) = Mixer::new();
        let mut mixer = builder.build();
        let id = ctrl.load(&wav(1, 44100, &[8192]));
        assert!(close(&stored(&mut mixer, id), &[0.25, 0.25]));
    }

    /// The mixing loop as it was before the i16 change: f32 samples, the same wrap-around.
    struct OldSound {
        data: Vec<f32>,
        sample: usize,
        looped: bool,
        volume: f32,
    }

    /// The old `fill_audio_buffer` loop for one sound. Returns the values of `buffer` not filled.
    fn old_mix(s: &mut OldSound, buffer: &mut [f32]) -> usize {
        let volume = s.volume;
        let mut remainder = buffer.len();
        loop {
            let data = &s.data[s.sample..];
            s.sample += remainder;
            let samples = match data.get(..remainder) {
                Some(data) => data,
                None => data,
            };
            for (b, x) in buffer.iter_mut().zip(samples) {
                *b += x * volume;
            }
            remainder -= samples.len();
            if remainder > 0 && s.looped {
                s.sample = 0;
                continue;
            }
            break;
        }
        remainder
    }

    /// Pseudo-random 16-bit values over the whole range, with the extremes at the start.
    fn values(count: usize, seed: u32) -> Vec<i16> {
        let mut x = seed;
        let mut v = vec![i16::MIN, i16::MAX];
        while v.len() < count {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            v.push((x >> 16) as u16 as i16);
        }
        v.truncate(count);
        v
    }

    /// Mixes `wav` in callbacks of `size` values with both loops and checks every buffer and
    /// every returned remainder is the same bit for bit.
    fn same_mix(wav: &[u8], looped: bool, volume: f32, size: usize) {
        let mut old = OldSound {
            data: load_samples_from_file(wav).unwrap(),
            sample: 0,
            looped,
            volume,
        };
        let total = old.data.len();
        let mut new = SoundState {
            sound_id: 0,
            play_id: 0,
            sample: 0,
            data: load_samples(wav).ok().unwrap(),
            looped,
            volume,
        };
        assert_eq!(new.data.values(), total);

        // A loop runs several times round; a sound that is not looped ends within these calls.
        let calls = if looped { 2 * total / size + 3 } else { total / size + 2 };
        let mut ended = false;
        for _ in 0..calls {
            let mut a = vec![0.0f32; size];
            let mut b = vec![0.0f32; size];
            let ra = old_mix(&mut old, &mut a);
            let rb = new.mix_into(&mut b);
            assert_eq!(ra, rb, "remainder, looped {looped} volume {volume} size {size}");
            let same = a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits());
            assert!(same, "buffer differs, looped {looped} volume {volume} size {size}: {a:?} {b:?}");
            if ra > 0 {
                ended = true;
                break;
            }
        }
        assert_eq!(ended, !looped);
    }

    /// A source of `frames` frames: 0 mono 44100, 1 stereo with equal channels, 2 stereo with
    /// different channels, 3 stereo at 22050 Hz (not the output rate, so it is kept as f32).
    fn source(kind: u8, frames: usize) -> Vec<u8> {
        match kind {
            0 => wav(1, 44100, &values(frames, 1)),
            1 => {
                let v = values(frames, 2);
                let eq: Vec<i16> = v.iter().flat_map(|&s| [s, s]).collect();
                wav(2, 44100, &eq)
            }
            2 => wav(2, 44100, &values(2 * frames, 3)),
            _ => wav(2, 22050, &values(2 * frames, 4)),
        }
    }

    #[test]
    fn the_mix_matches_the_old_f32_loop_bit_for_bit() {
        let mut cases = 0;
        for kind in 0..4 {
            // Sounds shorter than every buffer size, and longer than all of them.
            for frames in [1usize, 3, 500, 5000] {
                let bytes = source(kind, frames);
                for looped in [false, true] {
                    for volume in [1.0f32, 0.37] {
                        for size in [2usize, 64, 1000, 4096] {
                            same_mix(&bytes, looped, volume, size);
                            cases += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 4 * 4 * 2 * 2 * 4);
    }

    #[test]
    fn every_i16_value_is_the_same_f32_as_the_old_reader() {
        // All 65536 values, once each, in one mono file.
        let all: Vec<i16> = (0..=65535u32).map(|v| v as u16 as i16).collect();
        let bytes = wav(1, 44100, &all);
        let old = load_samples_from_file(&bytes).unwrap();
        let Samples::Mono16(new) = load_samples(&bytes).ok().unwrap() else {
            panic!("a 16-bit mono WAV at 44100 Hz is kept as i16");
        };
        assert_eq!(**new, all);
        for (k, &s) in all.iter().enumerate() {
            assert_eq!(old[2 * k].to_bits(), (s as f32 / 32768.0).to_bits(), "value {s}");
            assert_eq!(old[2 * k + 1].to_bits(), (s as f32 / 32768.0).to_bits(), "value {s}");
        }
    }

    #[test]
    fn stereo_with_equal_channels_is_kept_as_mono_and_others_are_not() {
        let equal = load_samples(&wav(2, 44100, &[5, 5, -7, -7])).ok().unwrap();
        assert!(matches!(equal, Samples::Mono16(ref v) if **v == [5, -7]));
        let different = load_samples(&wav(2, 44100, &[5, 6, -7, -7])).ok().unwrap();
        assert!(matches!(different, Samples::Stereo16(ref v) if **v == [5, 6, -7, -7]));
        let rate = load_samples(&wav(2, 22050, &[5, 5, 6, 6])).ok().unwrap();
        assert!(matches!(rate, Samples::F32(_)));
    }
}
