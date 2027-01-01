//! The beta's function 26 (0x48a97b4): a GIF played over the map.
//!
//! The rules ask with [`play`] (the event carries the picture's number beside the map, whether it
//! fills the screen and how many times it runs); the map's frame takes the request up with
//! [`frame`], a worker reads the file one frame at a time into a small bounded queue, and [`draw`]
//! puts the film over the map. The map's time stands still while it runs (the world view holds the
//! next events on [`busy`]). A file that is missing, broken or too big shows nothing: a line goes
//! to the log and the events go on.

use razdor::local;
use std::cell::RefCell;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use macroquad::prelude::*;
use razdor::rules::game::Game;

/// The biggest GIF file read (maps come from other players): 512 MB.
const GIF_BYTES: u64 = 512 << 20;
/// The longest side of the screen or of a frame, in pixels.
const GIF_MAX_SIDE: u16 = 4096;
/// The most pixels of the screen or of a frame (a 4096×4096 screen is past them).
const GIF_MAX_PIXELS: u64 = 16_000_000;
/// A frame delay of 0 counts as this many milliseconds.
const GIF_ZERO_DELAY_MS: u64 = 100;
/// A file of one frame is shown for this many seconds.
const GIF_ONE_FRAME_SECS: f64 = 3.0;
/// The frames the worker may keep ahead of the screen: the queue never exceeds it.
const GIF_QUEUE: usize = 3;

/// The disposal methods that act on the canvas, as the GIF standard's numbers (`gif`'s
/// `DisposalMethod`); 0 (Any) and 1 (Keep) leave it as it was.
const DISPOSE_BACKGROUND: u8 = 2;
const DISPOSE_PREVIOUS: u8 = 3;

/// Whether a file of `len` bytes may be opened (at most [`GIF_BYTES`]).
fn file_ok(len: u64) -> bool {
    len <= GIF_BYTES
}

/// Whether a screen or a frame of `w`×`h` fits the limits: both above 0, each side at most
/// [`GIF_MAX_SIDE`], and at most [`GIF_MAX_PIXELS`] pixels.
fn size_ok(w: u16, h: u16) -> bool {
    w > 0 && h > 0 && w <= GIF_MAX_SIDE && h <= GIF_MAX_SIDE && u64::from(w) * u64::from(h) <= GIF_MAX_PIXELS
}

/// The milliseconds a frame stays: a delay of 0 counts as [`GIF_ZERO_DELAY_MS`], else the delay's
/// centiseconds at 10 ms each.
fn stay_ms(delay_cs: u16) -> u64 {
    if delay_cs == 0 { GIF_ZERO_DELAY_MS } else { u64::from(delay_cs) * 10 }
}

/// The time a play ends at: a file of one frame stays [`GIF_ONE_FRAME_SECS`] seconds (Razdor's
/// choice), or its own stay when that is longer.
fn hold_for(play_frames: usize, frame_at: f64, hold_until: f64) -> f64 {
    if play_frames == 1 { hold_until.max(frame_at + GIF_ONE_FRAME_SECS) } else { hold_until }
}

/// One decoded frame: its rect on the screen, its delay, its disposal and its RGBA pixels.
#[derive(Debug, PartialEq)]
struct GifFrame {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    /// The delay in centiseconds (the GIF's own unit).
    delay_cs: u16,
    /// The disposal method, as the GIF standard's number (0..=3).
    dispose: u8,
    /// The pixels: `width * height * 4`, RGBA.
    rgba: Vec<u8>,
}

/// A message from the `gif-load` thread.
#[derive(Debug, PartialEq)]
enum Msg {
    /// The screen is known and fits: its size.
    Screen { width: u16, height: u16 },
    /// The next frame of the play.
    Frame(GifFrame),
    /// The play's last frame is on its way: the worker decoded every frame of this play.
    PlayEnd,
    /// The file cannot be shown: why (logged, the events go on).
    Broken(String),
}

/// The frames composited in order over an opaque black canvas (the transparent places black). A
/// frame's disposal is applied at the start of the next draw, as the GIF standard has it, so the
/// last frame holds between plays.
struct Composer {
    w: u16,
    h: u16,
    /// The canvas: RGBA, opaque black to start.
    canvas: Vec<u8>,
    /// The canvas as it was before the last frame was drawn (for the Previous disposal).
    prev: Option<Vec<u8>>,
    /// The last frame drawn: its rect on the screen.
    last: Option<(u16, u16, u16, u16)>,
    last_dispose: u8,
}

impl Composer {
    fn new(w: u16, h: u16) -> Composer {
        let mut canvas = vec![0u8; usize::from(w) * usize::from(h) * 4];
        // Opaque black: the transparent places are black.
        canvas.chunks_exact_mut(4).for_each(|px| px[3] = 255);
        Composer { w, h, canvas, prev: None, last: None, last_dispose: 0 }
    }

    /// Draws the frame over the canvas: the disposal of the frame before it first (a frame's
    /// disposal is applied when the next frame starts), then the frame's pixels — the transparent
    /// ones leave the canvas as it was.
    fn draw(&mut self, f: &GifFrame) {
        // The disposal of the frame before this one.
        if let Some((left, top, width, height)) = self.last {
            match self.last_dispose {
                DISPOSE_BACKGROUND => self.fill(left, top, width, height),
                DISPOSE_PREVIOUS => {
                    // The snapshot is taken: every draw replaces it with the frame's own.
                    if let Some(prev) = self.prev.take() {
                        self.restore(&prev, left, top, width, height);
                    }
                }
                _ => {}
            }
        }
        // The snapshot for this frame's Previous disposal: the canvas before it is drawn.
        self.prev = (f.dispose == DISPOSE_PREVIOUS).then(|| self.canvas.clone());
        // The frame's pixels over the canvas, its rect kept to the canvas.
        self.pixels(f);
        self.last = Some((f.left, f.top, f.width, f.height));
        self.last_dispose = f.dispose;
    }

    /// The frame's pixels over the canvas: a pixel with no colour (alpha 0) leaves the canvas as
    /// it was; the rest overwrite it. The frame's rect is kept to the canvas.
    fn pixels(&mut self, f: &GifFrame) {
        let (cw, ch) = (usize::from(self.w), usize::from(self.h));
        let (fw, fh) = (usize::from(f.width), usize::from(f.height));
        let (x0, y0) = (usize::from(f.left), usize::from(f.top));
        let (x1, y1) = ((x0 + fw).min(cw), (y0 + fh).min(ch));
        for y in y0..y1 {
            for x in x0..x1 {
                let si = ((y - y0) * fw + (x - x0)) * 4;
                if f.rgba[si + 3] == 0 {
                    continue;
                }
                let di = (y * cw + x) * 4;
                self.canvas[di..di + 4].copy_from_slice(&f.rgba[si..si + 4]);
            }
        }
    }

    /// Fills the last frame's rect (kept to the canvas) with opaque black — the Background disposal.
    fn fill(&mut self, left: u16, top: u16, width: u16, height: u16) {
        let (cw, ch) = (usize::from(self.w), usize::from(self.h));
        let (x0, y0) = (usize::from(left), usize::from(top));
        let (x1, y1) = ((x0 + usize::from(width)).min(cw), (y0 + usize::from(height)).min(ch));
        for y in y0..y1 {
            for x in x0..x1 {
                let di = (y * cw + x) * 4;
                self.canvas[di..di + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }

    /// Copies `src` over the canvas within the rect (kept to the canvas) — the Previous disposal.
    fn restore(&mut self, src: &[u8], left: u16, top: u16, width: u16, height: u16) {
        let cw = usize::from(self.w);
        let (x0, y0) = (usize::from(left), usize::from(top));
        let (x1, y1) = ((x0 + usize::from(width)).min(cw), (y0 + usize::from(height)).min(usize::from(self.h)));
        for y in y0..y1 {
            for x in x0..x1 {
                let si = (y * cw + x) * 4;
                self.canvas[si..si + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
}

/// What the map asked for: the file's path, the whole screen, the plays, and whether the file is
/// a temp one the worker removes when the film ends (the scene's).
struct Request {
    path: PathBuf,
    full: bool,
    plays: u16,
    /// The file is the scene's temp one: the worker removes it when the film ends.
    scene: bool,
}

/// The film on screen: the request, the worker's end, and the frames' timing.
struct Player {
    request: Request,
    rx: mpsc::Receiver<Msg>,
    /// Set when the film is closed: the worker stops at its next check.
    cancel: Arc<AtomicBool>,
    /// The screen's size, once the worker has sent it.
    screen: Option<(u16, u16)>,
    composer: Option<Composer>,
    /// The texture of the composited frame, made with the first frame.
    tex: Option<Texture2D>,
    /// The frame on screen now: its start and when its stay ends.
    frame_at: f64,
    hold_until: f64,
    /// The frames of the play on screen so far (one: 3 seconds).
    play_frames: usize,
    /// The plays left, the one on screen counted.
    plays_left: u16,
    /// The press on the frame the film started is ignored (it may still be down).
    just_started: bool,
    /// The file cannot be shown: the film ends.
    broken: bool,
}

impl Player {
    /// The film is over: its last play has had its stay, or the file cannot be shown.
    fn ended(&self) -> bool {
        self.broken || (self.plays_left == 0 && crate::ui::clock::now() >= self.hold_until)
    }
}

local! {
    /// The requests the rules asked for, taken up on the map's frame.
    static GIF_REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    /// The film on screen, on the map's frame only.
    static PLAYER: RefCell<Option<Player>> = const { RefCell::new(None) };
}

/// The beta's function 26 asks for the map's GIF: `file` the picture's number beside the map (its
/// `N.gif`), `full` the whole screen (the gold was 1), `plays` how many times it runs (the mana,
/// at least 1 — the rules hold it so). The file is the map's own folder's (function 25's), looked
/// up at the event's time; a missing file shows nothing and logs.
pub fn play(file: u8, full: bool, plays: u16, game: &Game) {
    let stem = match &game.origin {
        Some(razdor::rules::save::ScenarioRef::Map { file, .. }) => file.as_str(),
        _ => {
            razdor::diag!("gif {file}: the game has no map to take the folder from");
            return;
        }
    };
    let Some(dir) = razdor::rules::save::install_dir() else {
        razdor::diag!("gif {file}: no install");
        return;
    };
    let Some(folder) = super::audio::map_folder(&dir, stem) else {
        razdor::diag!("gif {file}: no folder beside the map");
        return;
    };
    let path = folder.join(format!("{file}.gif"));
    if !path.is_file() {
        razdor::diag!("gif {file}: no file beside the map");
        return;
    }
    GIF_REQUESTS.with(|q| q.borrow_mut().push(Request { path, full, plays, scene: false }));
}

/// The same request from a path (the snapshot scenes' film, built in code): the file is the
/// scene's temp one, removed when the film ends.
fn play_path(path: PathBuf, full: bool, plays: u16) {
    GIF_REQUESTS.with(|q| q.borrow_mut().push(Request { path, full, plays, scene: true }));
}

/// The film starts: the worker is sent the file and the bounded queue is made (the worker never
/// gets more than [`GIF_QUEUE`] frames ahead).
fn start(req: Request) -> Player {
    let (tx, rx) = mpsc::sync_channel(GIF_QUEUE);
    let cancel = Arc::new(AtomicBool::new(false));
    let plays = req.plays;
    let scene = req.scene;
    let spawned = std::thread::Builder::new().name("gif-load".into()).spawn({
        let cancel = Arc::clone(&cancel);
        let path = req.path.clone();
        move || decode_play(path, plays, cancel, tx, scene)
    });
    if let Err(e) = spawned {
        // The reader cannot start: the queue disconnects and the film ends at once.
        razdor::diag!("gif {}: the reader cannot start: {e}", req.path.display());
    }
    Player {
        request: req,
        rx,
        cancel,
        screen: None,
        composer: None,
        tex: None,
        frame_at: 0.0,
        hold_until: 0.0,
        play_frames: 0,
        plays_left: plays.max(1),
        just_started: true,
        broken: false,
    }
}

/// The map's frame: the requests are taken up, the film's frames are drawn on and its time
/// advanced, and a press closes the film (the press is the film's, the map does not see it: the
/// hotkeys, the game bar and the menus keep it). `dialogs_empty`: whether no
/// window is open; `held`: whether the map holds the dialogs — taken before this call, while
/// [`busy`] still sees the film. `true` while the film runs or loads.
pub fn frame(dialogs_empty: bool, held: bool) -> bool {
    let mut requests: Vec<Request> = GIF_REQUESTS.with(|q| std::mem::take(&mut *q.borrow_mut()));
    let mut player = PLAYER.with(|p| p.borrow_mut().take());
    // A press closes the film: not on the frame it started (the press that let it start may still
    // be down), and not while a window is open, unless the map holds it.
    let running = match player.as_mut() {
        None => false,
        Some(p) => {
            if p.just_started {
                p.just_started = false;
                true
            } else if press_closes(dialogs_empty, held, super::input::any_press()) {
                p.cancel.store(true, Ordering::Relaxed);
                // The press is the film's: the map's hotkeys, the game bar and the menus do not
                // see it.
                super::widgets::swallow_input();
                false
            } else {
                let now = crate::ui::clock::now();
                if tick(p, now) {
                    // The composited frame goes to the texture here, away from [`tick`], which
                    // the tests run without a window.
                    upload(p);
                }
                !p.ended()
            }
        }
    };
    if !running {
        player = None;
        // The next request starts (the rest wait for their turn).
        if !requests.is_empty() {
            player = Some(start(requests.remove(0)));
        }
    }
    // The requests left wait for the next frame.
    if !requests.is_empty() {
        GIF_REQUESTS.with(|q| q.borrow_mut().extend(requests));
    }
    let active = player.is_some();
    PLAYER.with(|p| *p.borrow_mut() = player);
    active
}

/// Whether a press closes the film: the press is the film's when no window
/// is open, or when the map holds the dialogs. The press on the frame the film started is ignored
/// in [`frame`] before this is asked.
fn press_closes(dialogs_empty: bool, held: bool, press: bool) -> bool {
    press && (dialogs_empty || held)
}

/// The film runs: the worker's messages are taken (the queue never exceeds its bound), one frame
/// is composited per call and its stay keeps before the next, and a broken
/// file ends the film. `now` is the map's frame time; the result is whether a frame was
/// composited (its texture is made in [`frame`], which has the window).
fn tick(p: &mut Player, now: f64) -> bool {
    // The frame's stay keeps: no frame is composited before it ends.
    if now < p.hold_until {
        return false;
    }
    let mut composited = false;
    loop {
        match p.rx.try_recv() {
            Ok(Msg::Screen { width, height }) => {
                p.screen = Some((width, height));
                if p.composer.as_ref().is_none_or(|c| c.w != width || c.h != height) {
                    p.composer = Some(Composer::new(width, height));
                }
            }
            Ok(Msg::Frame(f)) => {
                let Some((w, h)) = p.screen else { continue };
                let composer = p.composer.get_or_insert_with(|| Composer::new(w, h));
                composer.draw(&f);
                p.frame_at = now;
                p.hold_until = now + stay_ms(f.delay_cs) as f64 / 1000.0;
                p.play_frames += 1;
                // One frame per call: the rest keep in the queue until the stay ends.
                composited = true;
                break;
            }
            Ok(Msg::PlayEnd) => {
                p.hold_until = hold_for(p.play_frames, p.frame_at, p.hold_until);
                p.play_frames = 0;
                p.plays_left = p.plays_left.saturating_sub(1);
                // The stay after the play keeps too (a file of one frame stays three seconds):
                // the next play waits for it.
                if now < p.hold_until {
                    break;
                }
            }
            Ok(Msg::Broken(why)) => {
                razdor::diag!("gif {}: {why}", p.request.path.display());
                p.broken = true;
                break;
            }
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                // The worker is gone before the last play: the film cannot go on.
                if p.plays_left > 0 {
                    p.broken = true;
                }
                break;
            }
        }
    }
    composited
}

/// The composited frame goes to the texture: made once, then updated in place. The window is
/// needed, so this is done in [`frame`], away from [`tick`], which the tests run without one.
fn upload(p: &mut Player) {
    let Some((w, h)) = p.screen else { return };
    let Some(composer) = p.composer.as_ref() else { return };
    let canvas = &composer.canvas;
    match p.tex.as_mut() {
        Some(tex) => tex.update_from_bytes(u32::from(w), u32::from(h), canvas),
        None => p.tex = Some(Texture2D::from_rgba8(w, h, canvas)),
    }
}

/// The film over the map: the whole screen when the gold was 1 (black over it first, even before
/// the first frame, the film kept to its proportions on it), else at its own size in the original's
/// 1024×768 screen scale ([`chrome::k`]), scaled down to fit, centred — the map visible around it.
pub fn draw() {
    PLAYER.with(|p| {
        let guard = p.borrow();
        let Some(player) = guard.as_ref() else { return };
        let (win_w, win_h) = (super::frame_state::screen_w(), super::frame_state::screen_h());
        if player.request.full {
            draw_rectangle(0.0, 0.0, win_w, win_h, BLACK);
            if let (Some(tex), Some((w, h))) = (player.tex.as_ref(), player.screen) {
                let k = (win_w / f32::from(w)).min(win_h / f32::from(h));
                let (dw, dh) = (f32::from(w) * k, f32::from(h) * k);
                draw_texture_ex(tex, (win_w - dw) / 2.0, (win_h - dh) / 2.0, WHITE, DrawTextureParams { dest_size: Some(vec2(dw, dh)), ..Default::default() });
            }
        } else if let (Some(tex), Some((w, h))) = (player.tex.as_ref(), player.screen) {
            let k = super::chrome::k().min(win_w / f32::from(w)).min(win_h / f32::from(h));
            let (dw, dh) = (f32::from(w) * k, f32::from(h) * k);
            draw_texture_ex(tex, (win_w - dw) / 2.0, (win_h - dh) / 2.0, WHITE, DrawTextureParams { dest_size: Some(vec2(dw, dh)), ..Default::default() });
        }
    });
}

/// The film runs or loads (the player's place is taken): the next window waits until it ends.
pub fn busy() -> bool {
    PLAYER.with(|p| p.borrow().is_some())
}

/// The map is left: the film and its worker stop, and the requests wait no more.
pub fn stop() {
    GIF_REQUESTS.with(|q| q.borrow_mut().clear());
    PLAYER.with(|p| {
        let mut slot = p.borrow_mut();
        if let Some(player) = slot.as_mut() {
            player.cancel.store(true, Ordering::Relaxed);
        }
        *slot = None;
    });
}

/// The snapshot scene (`RAZDOR_SCENE=gif[:full]`): the beta's function 26's GIF over the map,
/// built in code (no .gif file is added to the repo) and played — the whole screen when `full`,
/// else at its own size.
pub fn scene(full: bool) {
    let path = std::env::temp_dir().join(format!("razdor-gif-scene-{}.gif", std::process::id()));
    if let Err(e) = std::fs::write(&path, sample_gif()) {
        razdor::diag!("gif scene: cannot be written: {e}");
        return;
    }
    play_path(path, full, 1);
}

// ------------------------------------------------------------------------------------------
// The GIFs built in code (the scene's and the tests'): one global palette, indexed frames.
// ------------------------------------------------------------------------------------------

/// The palette the code-built GIFs use: black, red, green, blue (the indices 0..=3).
const PAL: [u8; 12] = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];

/// A frame to encode: its rect on the screen, its delay (centiseconds), its disposal, its
/// transparent palette index and its indexed pixels (`width * height`).
struct EncodedFrame {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    delay_cs: u16,
    dispose: u8,
    transparent: Option<u8>,
    pixels: Vec<u8>,
}

/// Encodes a GIF from frames of indexed pixels over one global palette (the tests' and the scene's
/// GIFs are built in code: no .gif file is added to the repo).
fn coded_gif(w: u16, h: u16, frames: &[EncodedFrame]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut buf, w, h, &PAL).expect("the palette fits");
        for f in frames {
            let mut frame = gif::Frame::from_indexed_pixels(f.width, f.height, f.pixels.clone(), f.transparent);
            frame.left = f.left;
            frame.top = f.top;
            frame.delay = f.delay_cs;
            frame.dispose = gif::DisposalMethod::from_u8(f.dispose).unwrap_or(gif::DisposalMethod::Keep);
            enc.write_frame(&frame).expect("the frame fits");
        }
    } // the encoder's Drop writes the trailer
    buf
}

/// The scene's GIF: three frames of a red square moving right over a transparent background (the
/// map shows around it at its own size, black around it whole-screen), built in code.
fn sample_gif() -> Vec<u8> {
    let (w, h, sq) = (160u16, 120u16, 40u16);
    let mut frames = Vec::new();
    for n in 0..3u16 {
        let x = 10 + n * 40;
        let mut pixels = vec![0u8; usize::from(w) * usize::from(h)];
        for py in 0..h {
            for px in 0..w {
                if px >= x && px < x + sq && py >= 20 && py < 20 + sq {
                    pixels[usize::from(py) * usize::from(w) + usize::from(px)] = 1;
                }
            }
        }
        frames.push(EncodedFrame { left: 0, top: 0, width: w, height: h, delay_cs: 30, dispose: DISPOSE_BACKGROUND, transparent: Some(0), pixels });
    }
    coded_gif(w, h, &frames)
}

/// The worker: reads the file once per play, streaming its frames into the queue. A file that
/// cannot be shown ends the film (its reason is sent once); the queue never exceeds its bound.
/// The scene's temp file is removed when the film ends, whatever the way out.
fn decode_play(path: PathBuf, plays: u16, cancel: Arc<AtomicBool>, tx: mpsc::SyncSender<Msg>, scene: bool) {
    let _job = razdor::jobs::begin(razdor::jobs::Job::Effect, "gif");
    for _ in 0..plays {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Err(why) = decode_film(&path, &cancel, &tx) {
            let _ = tx.send(Msg::Broken(why));
            break;
        }
    }
    if scene {
        let _ = std::fs::remove_file(&path);
    }
}

/// Reads the file once: the screen's checks, then every frame (its size checked before its pixels
/// are read). The file is streamed (`read_info` buffers it); a frame is copied out before the next
/// is read. A file of no frames is an error.
fn decode_film(path: &Path, cancel: &AtomicBool, tx: &mpsc::SyncSender<Msg>) -> Result<(), String> {
    let len = std::fs::metadata(path).map_err(|e| format!("cannot be read: {e}"))?.len();
    if !file_ok(len) {
        return Err(format!("is over {} MB", GIF_BYTES >> 20));
    }
    let file = std::fs::File::open(path).map_err(|e| format!("cannot be read: {e}"))?;
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    // The decoder's own limit must fit the biggest frame's pixels (4 bytes each), or its
    // `buffer_size` (which unwraps) would be none.
    options.set_memory_limit(gif::MemoryLimit::Bytes(NonZeroU64::new(GIF_MAX_PIXELS * 4).unwrap()));
    let mut dec = options.read_info(file).map_err(|e| format!("cannot be read: {e}"))?;
    let (sw, sh) = (dec.width(), dec.height());
    if !size_ok(sw, sh) {
        return Err(format!("screen {}×{} is over the limits", sw, sh));
    }
    let _ = tx.send(Msg::Screen { width: sw, height: sh });
    let mut frames = 0usize;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        // The frame's own size fits too, before its pixels are read. Its fields are copied out
        // and the block ends: the decoder is free for the buffer's reads.
        let (left, top, fw, fh, delay_cs, dispose) = match dec.next_frame_info().map_err(|e| format!("cannot be read: {e}"))? {
            None => break,
            Some(info) => {
                if !size_ok(info.width, info.height) {
                    return Err(format!("frame {}×{} is over the limits", info.width, info.height));
                }
                (info.left, info.top, info.width, info.height, info.delay, info.dispose as u8)
            }
        };
        let mut buf = vec![0u8; dec.buffer_size()];
        dec.read_into_buffer(&mut buf).map_err(|e| format!("cannot be read: {e}"))?;
        let frame = GifFrame {
            left,
            top,
            width: fw,
            height: fh,
            delay_cs,
            dispose,
            rgba: buf,
        };
        // The receiver is gone when the film is closed: the worker ends quietly.
        if tx.send(Msg::Frame(frame)).is_err() {
            return Ok(());
        }
        frames += 1;
    }
    if frames == 0 {
        return Err("contains no frames".to_string());
    }
    let _ = tx.send(Msg::PlayEnd);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Writes `bytes` to a temp file named for the test, and returns its path.
    fn write_temp(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("razdor-gif-test-{name}-{}.gif", std::process::id()));
        std::fs::write(&path, bytes).expect("the temp file is written");
        path
    }

    /// A frame at a rect with a disposal and RGBA pixels (no delay: the tests composite, not time).
    fn frame_at(left: u16, top: u16, w: u16, h: u16, dispose: u8, rgba: Vec<u8>) -> GifFrame {
        GifFrame { left, top, width: w, height: h, delay_cs: 0, dispose, rgba }
    }

    /// An RGBA buffer of `w`×`h` pixels, all `rgba`.
    fn solid(w: u16, h: u16, rgba: [u8; 4]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
        for _ in 0..usize::from(w) * usize::from(h) {
            buf.extend_from_slice(&rgba);
        }
        buf
    }

    /// An indexed buffer of `w`×`h` pixels, all the palette index `idx`.
    fn indexed(w: u16, h: u16, idx: u8) -> Vec<u8> {
        vec![idx; usize::from(w) * usize::from(h)]
    }

    /// A player for the tests: the queue to feed and no window (the texture is made in
    /// [`frame`], away from [`tick`], which the tests run).
    fn test_player(rx: mpsc::Receiver<Msg>, plays: u16) -> Player {
        Player {
            request: Request { path: PathBuf::from("test.gif"), full: false, plays, scene: false },
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            screen: None,
            composer: None,
            tex: None,
            frame_at: 0.0,
            hold_until: 0.0,
            play_frames: 0,
            plays_left: plays.max(1),
            just_started: false,
            broken: false,
        }
    }

    /// A 2×2 red frame with a delay of `delay_cs` (the tests time with it: 25 cs is 250 ms,
    /// exact in binary).
    fn timed_frame(delay_cs: u16) -> GifFrame {
        GifFrame { left: 0, top: 0, width: 2, height: 2, delay_cs, dispose: 1, rgba: solid(2, 2, [255, 0, 0, 255]) }
    }

    #[test]
    fn the_limits_and_the_timing() {
        // The file cap: 512 MB is the most, a byte past it is not.
        assert!(file_ok(GIF_BYTES));
        assert!(!file_ok(GIF_BYTES + 1));
        // The screen and the frame: a side past 4096, no side, or past 16 million pixels is not.
        assert!(size_ok(4000, 4000)); // 16 million pixels, at the cap
        assert!(!size_ok(4096, 4096)); // past 16 million pixels
        assert!(!size_ok(5000, 100)); // a side past 4096
        assert!(!size_ok(0, 100)); // no width
        assert!(!size_ok(100, 0)); // no height
        // A delay of 0 counts as 100 ms, else the centiseconds at 10 ms each.
        assert_eq!(stay_ms(0), 100);
        assert_eq!(stay_ms(1), 10);
        assert_eq!(stay_ms(30), 300);
        // A file of one frame stays 3 seconds, the frame's own stay at most.
        assert_eq!(hold_for(1, 10.0, 10.5), 13.0);
        assert_eq!(hold_for(1, 10.0, 20.0), 20.0);
        assert_eq!(hold_for(3, 10.0, 10.5), 10.5);
    }

    #[test]
    fn the_composer_keeps_and_clears() {
        // Keep (and Any): the next frame draws over the last, nothing is cleared.
        let mut c = Composer::new(4, 2);
        c.draw(&frame_at(0, 0, 2, 2, 1, solid(2, 2, [255, 0, 0, 255])));
        c.draw(&frame_at(2, 0, 2, 2, 1, solid(2, 2, [0, 255, 0, 255])));
        assert_eq!(&c.canvas[0..4], &[255, 0, 0, 255]);
        assert_eq!(&c.canvas[8..12], &[0, 255, 0, 255]);

        // Background: the last frame's rect is cleared to black before the next is drawn.
        let mut c = Composer::new(4, 2);
        c.draw(&frame_at(0, 0, 2, 2, DISPOSE_BACKGROUND, solid(2, 2, [255, 0, 0, 255])));
        c.draw(&frame_at(0, 0, 2, 2, DISPOSE_BACKGROUND, solid(2, 2, [0, 255, 0, 255])));
        assert_eq!(&c.canvas[0..4], &[0, 255, 0, 255]);

        // Previous: the last frame's rect is restored to what it was before it was drawn, at the
        // start of the next draw.
        let mut c = Composer::new(4, 2);
        c.draw(&frame_at(0, 0, 2, 2, 1, solid(2, 2, [255, 0, 0, 255]))); // red, Keep
        c.draw(&frame_at(0, 0, 2, 2, DISPOSE_PREVIOUS, solid(2, 2, [0, 255, 0, 255]))); // green, Previous
        c.draw(&frame_at(2, 0, 2, 2, 1, solid(2, 2, [0, 0, 255, 255]))); // blue, triggers the restore
        assert_eq!(&c.canvas[0..4], &[255, 0, 0, 255]); // (0,0) restored to red
        assert_eq!(&c.canvas[8..12], &[0, 0, 255, 255]); // (2,0) blue
    }

    #[test]
    fn the_composer_transparent_and_clipped() {
        // A transparent pixel (alpha 0) leaves the canvas as it was; the frame's rect is kept to
        // the canvas.
        let mut c = Composer::new(4, 2);
        c.draw(&frame_at(0, 0, 4, 2, 1, solid(4, 2, [255, 0, 0, 255]))); // red everywhere
        let mut rgba = solid(2, 2, [0, 255, 0, 255]);
        rgba[3] = 0; // the frame's first pixel is transparent
        // The frame's rect (left 3, width 2) goes past the canvas (4 wide): only x 3 shows.
        c.draw(&frame_at(3, 0, 2, 2, 1, rgba));
        assert_eq!(&c.canvas[12..16], &[255, 0, 0, 255]); // (3,0): transparent, keeps red
        assert_eq!(&c.canvas[0..4], &[255, 0, 0, 255]); // (0,0): still the first frame's red
    }

    #[test]
    fn the_worker_reads_the_frames() {
        // A two-frame GIF: the worker sends the screen, both frames and the play's end.
        let gif = coded_gif(4, 2, &[
            EncodedFrame { left: 0, top: 0, width: 4, height: 2, delay_cs: 5, dispose: 1, transparent: None, pixels: indexed(4, 2, 1) },
            EncodedFrame { left: 0, top: 0, width: 4, height: 2, delay_cs: 7, dispose: 1, transparent: None, pixels: indexed(4, 2, 2) },
        ]);
        let path = write_temp("reads", &gif);
        let (tx, rx) = mpsc::sync_channel(10);
        decode_film(&path, &AtomicBool::new(false), &tx).unwrap();
        drop(tx);
        let mut msgs = Vec::new();
        while let Ok(m) = rx.recv() {
            msgs.push(m);
        }
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[0], Msg::Screen { width: 4, height: 2 });
        assert!(matches!(&msgs[1], Msg::Frame(f) if f.delay_cs == 5 && f.rgba[0..4] == [255, 0, 0, 255]));
        assert!(matches!(&msgs[2], Msg::Frame(f) if f.delay_cs == 7 && f.rgba[0..4] == [0, 255, 0, 255]));
        assert_eq!(msgs[3], Msg::PlayEnd);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_worker_runs_the_plays() {
        // A one-frame GIF run 3 times: the worker re-decodes it per play — three screens, three
        // frames and three play-ends, in order.
        let gif = coded_gif(4, 2, &[EncodedFrame { left: 0, top: 0, width: 4, height: 2, delay_cs: 5, dispose: 1, transparent: None, pixels: indexed(4, 2, 3) }]);
        let path = write_temp("plays", &gif);
        let (tx, rx) = mpsc::sync_channel(GIF_QUEUE);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || decode_play(worker_path, 3, cancel, tx, false));
        let mut msgs = Vec::new();
        while msgs.len() < 9 {
            if let Ok(m) = rx.recv() {
                msgs.push(m);
            }
        }
        worker.join().unwrap();
        assert_eq!(msgs.iter().filter(|m| **m == Msg::Screen { width: 4, height: 2 }).count(), 3);
        assert_eq!(msgs.iter().filter(|m| matches!(m, Msg::Frame(_))).count(), 3);
        assert_eq!(msgs.iter().filter(|m| **m == Msg::PlayEnd).count(), 3);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_worker_refuses_what_it_cannot_show() {
        // A broken file (not a GIF at all): an error, not a panic.
        let path = write_temp("broken", b"this is not a gif");
        let (tx, _rx) = mpsc::sync_channel(1);
        assert!(decode_film(&path, &AtomicBool::new(false), &tx).is_err());
        let _ = std::fs::remove_file(&path);

        // A cut file (a valid GIF cut in half): an error, not a panic.
        let gif = coded_gif(4, 2, &[EncodedFrame { left: 0, top: 0, width: 4, height: 2, delay_cs: 5, dispose: 1, transparent: None, pixels: indexed(4, 2, 1) }]);
        let cut = &gif[..gif.len() / 2];
        let path = write_temp("cut", cut);
        let (tx, _rx) = mpsc::sync_channel(1);
        assert!(decode_film(&path, &AtomicBool::new(false), &tx).is_err());
        let _ = std::fs::remove_file(&path);

        // A file of no frames (a header and a trailer): an error, not a panic.
        let mut no_frames = Vec::new();
        {
            let _enc = gif::Encoder::new(&mut no_frames, 4, 2, &PAL).unwrap();
        }
        let path = write_temp("noframes", &no_frames);
        let (tx, _rx) = mpsc::sync_channel(1);
        assert!(decode_film(&path, &AtomicBool::new(false), &tx).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_coded_gif_round_trips() {
        // The GIF built in code reads back as the pixels put in: red over a transparent black.
        let gif = coded_gif(2, 2, &[EncodedFrame { left: 0, top: 0, width: 2, height: 2, delay_cs: 5, dispose: 1, transparent: Some(0), pixels: vec![1, 1, 0, 0] }]);
        let path = write_temp("roundtrip", &gif);
        let (tx, rx) = mpsc::sync_channel(10);
        decode_film(&path, &AtomicBool::new(false), &tx).unwrap();
        drop(tx);
        let mut frame = None;
        while let Ok(m) = rx.recv() {
            if let Msg::Frame(f) = m {
                frame = Some(f);
            }
        }
        let f = frame.expect("the frame is read");
        // Index 1 is red and opaque; index 0 is the transparent black.
        assert_eq!(&f.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&f.rgba[4..8], &[255, 0, 0, 255]);
        assert_eq!(&f.rgba[8..12], &[0, 0, 0, 0]);
        assert_eq!(&f.rgba[12..16], &[0, 0, 0, 0]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn one_frame_per_call_and_none_before_the_stay() {
        // The worker's messages: the screen, three frames (250 ms each) and the play's end.
        let (tx, rx) = mpsc::sync_channel(10);
        tx.send(Msg::Screen { width: 2, height: 2 }).unwrap();
        for _ in 0..3 {
            tx.send(Msg::Frame(timed_frame(25))).unwrap();
        }
        tx.send(Msg::PlayEnd).unwrap();
        drop(tx);
        let mut p = test_player(rx, 1);
        // The first call takes the screen and composites the first frame, and breaks: one frame
        // per call.
        assert!(tick(&mut p, 100.0));
        assert_eq!(p.screen, Some((2, 2)));
        assert_eq!(p.frame_at, 100.0);
        assert_eq!(p.hold_until, 100.25);
        assert_eq!(p.play_frames, 1);
        // Before the stay ends, no frame is composited.
        assert!(!tick(&mut p, 100.125));
        assert_eq!(p.play_frames, 1);
        // After it ends, the next frame, with its own stay.
        assert!(tick(&mut p, 100.25));
        assert_eq!(p.play_frames, 2);
        assert_eq!(p.hold_until, 100.5);
        // The third frame waits for its stay too.
        assert!(!tick(&mut p, 100.375));
        assert!(tick(&mut p, 100.5));
        assert_eq!(p.play_frames, 3);
        assert_eq!(p.hold_until, 100.75);
        // The play's end: the last frame's stay has ended, the film is over.
        assert!(!tick(&mut p, 100.75));
        assert_eq!(p.plays_left, 0);
        assert_eq!(p.play_frames, 0);
    }

    #[test]
    fn the_stay_after_play_end_keeps_between_the_plays() {
        // A two-frame GIF (250 ms each) run twice: the second play starts only after the first
        // play's last frame has had its stay.
        let (tx, rx) = mpsc::sync_channel(10);
        tx.send(Msg::Screen { width: 2, height: 2 }).unwrap();
        for _ in 0..2 {
            for _ in 0..2 {
                tx.send(Msg::Frame(timed_frame(25))).unwrap();
            }
            tx.send(Msg::PlayEnd).unwrap();
        }
        drop(tx);
        let mut p = test_player(rx, 2);
        assert!(tick(&mut p, 100.0)); // the first play's first frame
        assert!(tick(&mut p, 100.25)); // the first play's last frame
        assert_eq!(p.hold_until, 100.5);
        // The stay between the plays keeps: nothing is composited before it ends.
        assert!(!tick(&mut p, 100.375));
        // When it ends, the play's end is read and the next play's first frame is composited
        // with it.
        assert!(tick(&mut p, 100.5));
        assert_eq!(p.plays_left, 1);
        assert_eq!(p.play_frames, 1);
        assert_eq!(p.hold_until, 100.75);
        // The second play's last frame and its end.
        assert!(tick(&mut p, 100.75));
        assert!(!tick(&mut p, 101.0));
        assert_eq!(p.plays_left, 0);
        assert_eq!(p.play_frames, 0);
    }

    #[test]
    fn a_one_frame_file_stays_three_seconds_per_play() {
        // A one-frame GIF (250 ms) run twice: each play stays three seconds (Razdor's choice),
        // the frame's own stay at most.
        let (tx, rx) = mpsc::sync_channel(10);
        tx.send(Msg::Screen { width: 2, height: 2 }).unwrap();
        for _ in 0..2 {
            tx.send(Msg::Frame(timed_frame(25))).unwrap();
            tx.send(Msg::PlayEnd).unwrap();
        }
        drop(tx);
        let mut p = test_player(rx, 2);
        // The first play: the frame at 100.0, its stay until 100.25, then the play's end keeps
        // the frame to 103.0.
        assert!(tick(&mut p, 100.0));
        assert_eq!(p.hold_until, 100.25);
        assert!(!tick(&mut p, 100.25));
        assert_eq!(p.hold_until, 103.0);
        assert_eq!(p.plays_left, 1);
        // The stay keeps: nothing before 103.0.
        assert!(!tick(&mut p, 102.9));
        // The second play at 103.0: three more seconds.
        assert!(tick(&mut p, 103.0));
        assert_eq!(p.frame_at, 103.0);
        assert_eq!(p.hold_until, 103.25);
        assert!(!tick(&mut p, 103.25));
        assert_eq!(p.hold_until, 106.0);
        assert_eq!(p.plays_left, 0);
        // Nothing left: the film is over.
        assert!(!tick(&mut p, 106.0));
    }

    #[test]
    fn a_broken_file_ends_the_film() {
        // A broken file: the frame keeps until its stay ends, then the reason is logged once and
        // the film ends.
        let (tx, rx) = mpsc::sync_channel(10);
        tx.send(Msg::Screen { width: 2, height: 2 }).unwrap();
        tx.send(Msg::Frame(timed_frame(25))).unwrap();
        tx.send(Msg::Broken("is broken".into())).unwrap();
        drop(tx);
        let mut p = test_player(rx, 1);
        assert!(tick(&mut p, 100.0)); // the frame is composited
        // The stay keeps: the broken end is not read before it.
        assert!(!tick(&mut p, 100.125));
        assert!(!p.broken);
        // When the stay ends, the broken end is read once: the film ends.
        assert!(!tick(&mut p, 100.25));
        assert!(p.broken);
    }

    #[test]
    fn the_queue_binds_the_worker() {
        // A 50-frame GIF, the queue unread: the worker waits on the full queue, and once the
        // film is cancelled it sends no more than the queue's bound plus the screen.
        let frames: Vec<EncodedFrame> = (0..50)
            .map(|_| EncodedFrame { left: 0, top: 0, width: 2, height: 2, delay_cs: 1, dispose: 1, transparent: None, pixels: indexed(2, 2, 1) })
            .collect();
        let gif = coded_gif(2, 2, &frames);
        let path = write_temp("queue", &gif);
        let (tx, rx) = mpsc::sync_channel(GIF_QUEUE);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_path = path.clone();
        let worker_cancel = Arc::clone(&cancel);
        let worker = std::thread::spawn(move || decode_play(worker_path, 1, worker_cancel, tx, true));
        std::thread::sleep(Duration::from_millis(150));
        // The worker waits on the full queue: it is not done.
        assert!(!worker.is_finished());
        // The film is cancelled: the worker ends at its next check.
        cancel.store(true, Ordering::Relaxed);
        // Drain what the queue holds: the screen and at most the queue's bound of frames.
        let mut sent = 0;
        while let Ok(m) = rx.recv_timeout(Duration::from_secs(2)) {
            sent += 1;
            assert!(matches!(m, Msg::Screen { .. } | Msg::Frame(_)));
        }
        worker.join().unwrap();
        assert!(sent <= GIF_QUEUE + 1);
        assert!(!path.exists()); // the worker removed the scene's temp file
    }

    #[test]
    fn closing_the_film_ends_the_worker_waiting_on_send() {
        // The film is closed while the worker waits on the full queue: dropping the receiver
        // ends the worker — its send fails, it ends quietly.
        let frames: Vec<EncodedFrame> = (0..10)
            .map(|_| EncodedFrame { left: 0, top: 0, width: 2, height: 2, delay_cs: 1, dispose: 1, transparent: None, pixels: indexed(2, 2, 1) })
            .collect();
        let gif = coded_gif(2, 2, &frames);
        let path = write_temp("closing", &gif);
        let (tx, rx) = mpsc::sync_channel(GIF_QUEUE);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || decode_play(worker_path, 1, cancel, tx, true));
        std::thread::sleep(Duration::from_millis(150)); // the worker waits on the full queue
        drop(rx);
        worker.join().unwrap(); // the worker ends, it does not hang
        assert!(!path.exists()); // the worker removed the scene's temp file
    }

    #[test]
    fn the_press_closes_the_film() {
        // The press rule: the press closes the film when no window is
        // open, or when the map holds the dialogs; without a press, nothing closes.
        assert!(press_closes(true, false, true)); // no window open, a press
        assert!(press_closes(true, true, true)); // the map holds the dialogs, a press
        assert!(press_closes(false, true, true)); // a window is open, but the map holds it
        assert!(!press_closes(false, false, true)); // a window is open, the map holds nothing
        assert!(!press_closes(true, true, false)); // no press
        assert!(!press_closes(false, true, false)); // no press
    }
}
