//! Measures embedded playback: `cargo run -p mpv-surface --example spike -- <url-or-file>
//! [--render WxH] [--secs N] [--hwdec MODE] [--mute]`. Prints one line a second (frames pushed,
//! render and readback times, Rune draws, process CPU and RSS) and a summary, then quits.
//! `MPV_SURFACE_DUMP=frame.ppm` writes the 60th frame, to check orientation and colour.

use mpv_surface::{Options, Player};
use rune::{AppSpec, Cx, El, NativeSurface, SurfaceFit, Tx, Waker, col, el};
use std::time::{Duration, Instant};

struct Spike {
    surface: NativeSurface,
    player: Option<Player>,
    url: String,
    render: [u32; 2],
    secs: f64,
    hwdec: String,
    mute: bool,
    started: Option<Instant>,
    last: Option<(Instant, u64, (u64, u64))>,
    totals: Totals,
}

#[derive(Default)]
struct Totals {
    render: Vec<f32>,
    readback: Vec<f32>,
    fps: Vec<f32>,
    cpu: Vec<f32>,
    rss_mb: f32,
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn init() -> Spike {
    let args = rune::extra_args();
    let url = args.iter().find(|a| !a.starts_with("--") && !is_value(args, a)).cloned().unwrap_or_default();
    let render = arg(args, "--render")
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?])))
        .unwrap_or([1920, 1080]);
    Spike {
        surface: NativeSurface::new(),
        player: None,
        url,
        render,
        secs: arg(args, "--secs").and_then(|s| s.parse().ok()).unwrap_or(15.0),
        hwdec: arg(args, "--hwdec").unwrap_or_else(|| "auto-safe".into()),
        mute: args.iter().any(|a| a == "--mute"),
        started: None,
        last: None,
        totals: Totals::default(),
    }
}

fn is_value(args: &[String], a: &String) -> bool {
    args.windows(2).any(|w| w[0].starts_with("--") && matches!(w[0].as_str(), "--render" | "--secs" | "--hwdec") && &w[1] == a)
}

fn setup(s: &mut Spike, waker: Waker) {
    s.surface.set_waker(waker.clone());
    let mut options = Options::default();
    options.options.push(("hwdec".into(), s.hwdec.clone()));
    if s.mute {
        options.options.push(("mute".into(), "yes".into()));
    }
    // `SPIKE_MPV_OPTS="name=value;name=value"` passes extra mpv options through.
    for pair in std::env::var("SPIKE_MPV_OPTS").unwrap_or_default().split(';').filter(|p| !p.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            options.options.push((k.into(), v.into()));
        }
    }
    if let Ok(level) = std::env::var("SPIKE_MPV_LOG") {
        options.options.push(("terminal".into(), "yes".into()));
        options.options.push(("msg-level".into(), level));
    }
    match Player::new(s.surface.clone(), &options, waker) {
        Ok(p) => {
            p.set_size(s.render);
            if let Err(e) = p.load(&s.url) {
                eprintln!("spike: load failed: {e}");
            }
            s.player = Some(p);
        }
        Err(e) => eprintln!("spike: player failed to start: {e}"),
    }
}

fn proc_ticks() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = stat.rsplit_once(')').map_or("", |(_, r)| r);
    let f: Vec<&str> = after.split_whitespace().collect();
    // Fields after the comm: state is [0], utime is field 14 -> [11], stime 15 -> [12].
    f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
}

fn rss_mb() -> f32 {
    let statm = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let pages: f32 = statm.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    pages * 4096.0 / 1_048_576.0
}

fn pct(v: &mut [f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    v[((v.len() - 1) as f32 * p).round() as usize]
}

fn poll(s: &mut Spike, _: f64, tx: &mut Tx) -> bool {
    let Some(player) = s.player.as_ref() else { return false };
    let now = Instant::now();
    let started = *s.started.get_or_insert(now);
    tx.wake_after(Duration::from_millis(1000));
    let (prev_at, prev_ticks, prev_draws) = *s.last.get_or_insert((now, proc_ticks(), s.surface.counts()));
    let dt = (now - prev_at).as_secs_f32();
    if dt < 0.95 {
        return false;
    }
    let ticks = proc_ticks();
    let draws = s.surface.counts();
    let mut st = player.take_stats();
    let status = player.status();
    let cpu = (ticks - prev_ticks) as f32 / 100.0 / dt * 100.0;
    let fps = st.frames as f32 / dt;
    let rss = rss_mb();
    eprintln!(
        "t={:>5.1}s {:?} hwdec={} pushed={:>5.1}/s render p50 {:.2} p95 {:.2} ms readback p50 {:.2} p95 {:.2} max {:.2} ms @{}x{} | rune draws {}/s | cpu {:.0}% rss {:.0} MB | mpv dropped {} (decoder {}) pos {:.1}",
        (now - started).as_secs_f32(), status.phase, status.hwdec, fps,
        pct(&mut st.render_ms, 0.5), pct(&mut st.render_ms, 0.95),
        pct(&mut st.readback_ms, 0.5), pct(&mut st.readback_ms, 0.95), pct(&mut st.readback_ms, 1.0),
        st.size[0], st.size[1], (draws.1 - prev_draws.1) as f32 / dt,
        cpu, rss, status.dropped_frames, status.decoder_dropped_frames, status.time,
    );
    if (now - started).as_secs_f32() > 3.0 {
        s.totals.render.extend(&st.render_ms);
        s.totals.readback.extend(&st.readback_ms);
        s.totals.fps.push(fps);
        s.totals.cpu.push(cpu);
        s.totals.rss_mb = s.totals.rss_mb.max(rss);
    }
    s.last = Some((now, ticks, draws));
    if (now - started).as_secs_f64() >= s.secs {
        let t = &mut s.totals;
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
        eprintln!(
            "SUMMARY render {}x{}: pushed mean {:.1}/s, render p50 {:.2} p95 {:.2} ms, readback p50 {:.2} p95 {:.2} p99 {:.2} ms, cpu mean {:.0}% (of one core), peak rss {:.0} MB, mpv dropped {} decoder dropped {}, hwdec {}",
            s.render[0], s.render[1], mean(&t.fps), pct(&mut t.render, 0.5), pct(&mut t.render, 0.95),
            pct(&mut t.readback, 0.5), pct(&mut t.readback, 0.95), pct(&mut t.readback, 0.99),
            mean(&t.cpu), t.rss_mb, status.dropped_frames, status.decoder_dropped_frames, status.hwdec,
        );
        s.player = None;
        tx.quit();
    }
    true
}

fn view(s: &Spike, _: &mut Cx<Spike>) -> El {
    col().w_full().h_full().fill(rune::Color::BLACK).child(
        el().key("video").w_full().h_full().native_surface(&s.surface, SurfaceFit::Fit),
    )
}

fn main() {
    rune::run(AppSpec { setup: Some(setup), poll: Some(poll), ..AppSpec::new("Player spike", (1280.0, 720.0), init, view) });
}
