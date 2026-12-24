use artic::Report;
use artic::render::{RenderError, Renderer, Scene, SurfaceId, SurfaceView, Target, TargetKind};
use artic_draw::{Document, Input, Pairs, Row, Window, run};
use artic_platform::{
    AppHandler, Clock, Code, HostContext, HostEvent, Key, KeyState, KeyValue, NamedKey,
    PointerWheel, StageTimes, SurfaceInfo, SurfaceLoss, TextInput, Waker, WheelDelta,
};
use artic_vello::Settings;
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::rc::Rc;
use std::time::Duration;

#[path = "../../../tools/bench/memory.rs"]
mod memory;

const EVENTS: usize = 500;
const INTERVAL: Duration = Duration::from_millis(37);
const SETTLE: Duration = Duration::from_secs(2);
const LIMIT: Duration = Duration::from_secs(120);

#[derive(Clone)]
struct Shared(Rc<RefCell<artic_vello::Renderer>>);

impl Renderer for Shared {
    fn accepts(&self, kind: TargetKind) -> bool {
        self.0.borrow().accepts(kind)
    }

    fn render(&mut self, scene: &Scene, surface: SurfaceView<'_>) -> Result<(), RenderError> {
        self.0.borrow_mut().render(scene, surface)
    }

    fn set_clock(&mut self, clock: Clock) {
        self.0.borrow_mut().set_clock(clock);
    }

    fn waited(&self) -> Duration {
        self.0.borrow().waited()
    }

    fn surface_lost(&mut self, surface: SurfaceId) {
        self.0.borrow_mut().surface_lost(surface);
    }
}

struct Script {
    input: Input<Shared>,
    renderer: Shared,
    stages: Rc<Cell<Option<StageTimes>>>,
    window: Window,
    deadline: Duration,
    next: Option<Duration>,
    sent: usize,
    pairs: Pairs,
    result: Rc<RefCell<Option<Vec<Row>>>>,
}

impl Script {
    fn new(
        mut input: Input<Shared>,
        renderer: Shared,
        result: Rc<RefCell<Option<Vec<Row>>>>,
    ) -> Self {
        let stages = Rc::new(Cell::new(None));
        let submitted = Rc::clone(&stages);
        input.hooks().after_present(move |_, _, stats| {
            if stats.rendered {
                submitted.set(Some(stats.times));
            }
        });
        Self {
            input,
            renderer,
            stages,
            window: Window::default(),
            deadline: LIMIT,
            next: None,
            sent: 0,
            pairs: Pairs::default(),
            result,
        }
    }

    fn load(step: &str) -> io::Result<()> {
        let load = fs::read_to_string("/proc/loadavg")?;
        let average = load
            .split_ascii_whitespace()
            .next()
            .ok_or_else(|| io::Error::other("empty load average"))?;
        println!("v1\tload\t{step}\t{average}");
        Ok(())
    }

    fn memory(&self, name: &str) -> io::Result<()> {
        Self::load(name)?;
        let sample = memory::snapshot()?;
        let rollup = fs::read_to_string("/proc/self/smaps_rollup")?;
        let swap = rollup
            .lines()
            .find(|line| line.starts_with("Swap:"))
            .ok_or_else(|| io::Error::other("missing Swap in smaps_rollup"))?;
        println!("v1\tswap\t{name}\t{swap}");
        if !swap.split_ascii_whitespace().eq(["Swap:", "0", "kB"]) {
            return Err(io::Error::other("expected zero swap"));
        }
        sample.write_record(io::stdout().lock(), name)?;
        let gpu = self.renderer.0.borrow().gpu_memory();
        println!(
            "v1\tgpu_memory\t{name}\t{}",
            gpu.map(|v| v.to_string()).unwrap_or_default()
        );
        Ok(())
    }

    fn event_at(&self, surface: SurfaceId) -> (&'static str, HostEvent) {
        if self.sent >= EVENTS {
            let wheel = PointerWheel {
                delta: WheelDelta::Lines { x: 0.0, y: 20.0 },
                position: Default::default(),
                modifiers: Default::default(),
            };
            return ("wheel", HostEvent::PointerWheel { surface, wheel });
        }
        const TEXT: &str = "let value = read(source, index) + offset; // ok.";
        const GROUP: usize = TEXT.len() + 2;
        let index = self.sent % GROUP;
        if index == GROUP - 1 {
            let key = Key {
                logical: KeyValue::Named(NamedKey::Enter),
                physical: Code::Enter,
                state: KeyState::Down,
                repeat: false,
                modifiers: Default::default(),
            };
            return ("key", HostEvent::Key { surface, key });
        }
        let text = if index == 0 {
            (self.sent / GROUP).to_string()
        } else {
            TEXT[index - 1..index].to_owned()
        };
        (
            "key",
            HostEvent::TextInput {
                surface,
                text: TextInput { text },
            },
        )
    }

    fn step(&mut self, cx: &mut dyn HostContext) -> io::Result<()> {
        let (surface, info) = self
            .window
            .current()
            .ok_or_else(|| io::Error::other("no window"))?;
        if self.sent == 0 {
            self.memory("artic-draw.open")?;
        } else if self.sent == EVENTS {
            let doc = self.input.document();
            if doc.lines().len() != 10_010 || doc.first() != 0 {
                return Err(io::Error::other("unexpected file after typing"));
            }
            Self::load("scroll")?;
        }
        {
            let mut gpu = self.renderer.0.borrow_mut();
            self.pairs.gpu_time(gpu.gpu_timing(), gpu.take_gpu_time())?;
        }
        if self.sent == EVENTS * 2 {
            if self.input.document().first() != 10_000 {
                return Err(io::Error::other("scroll did not reach the last page"));
            }
            let rows = std::mem::take(&mut self.pairs).finish()?;
            self.memory("artic-draw.used")?;
            println!(
                "v1\twindow\t{}\t{}\t{}\t{}",
                info.size.width,
                info.size.height,
                info.scale,
                info.refresh_rate.map(|v| v.to_string()).unwrap_or_default()
            );
            self.result.replace(Some(rows));
            self.next = None;
            cx.exit();
            return Ok(());
        }
        let (kind, event) = self.event_at(surface);
        let start = cx.clock().now();
        self.input.event(cx, event);
        self.sent += 1;
        let revision = self.input.document().revision();
        if revision != self.sent as u64 {
            return Err(io::Error::other("scripted input had no effect"));
        }
        self.pairs.pressed(kind, revision, start);
        self.next = Some(start + INTERVAL);
        Ok(())
    }

    fn expired(&self, cx: &mut dyn HostContext) -> bool {
        if cx.clock().now() >= self.deadline {
            self.input.fail("drawing benchmark exceeded 120 seconds");
        }
        if self.input.failed() {
            cx.exit();
            return true;
        }
        false
    }

    fn report(rows: &[Row]) -> io::Result<()> {
        let kinds = ["key", "wheel"];
        if rows.len() != 2 * EVENTS
            || kinds
                .iter()
                .any(|kind| rows.iter().filter(|r| r.kind == *kind).count() != EVENTS)
        {
            return Err(io::Error::other("expected 500 keys and 500 wheel events"));
        }
        for (index, row) in rows.iter().enumerate() {
            println!(
                "v1\tlatency\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                row.kind,
                index + 1,
                row.revision,
                row.start.as_nanos(),
                row.end.as_nanos(),
                (row.end - row.start).as_nanos(),
                row.stages.layout.as_nanos(),
                row.stages.record.as_nanos(),
                row.stages.render.as_nanos(),
                row.wait.as_nanos(),
                row.gpu
                    .map(|t| t.as_nanos().to_string())
                    .unwrap_or_default()
            );
        }
        for kind in kinds {
            let mut times = Vec::with_capacity(EVENTS);
            let mut missing = 0;
            for row in rows.iter().filter(|r| r.kind == kind) {
                times.push((row.end - row.start).as_nanos());
                missing += usize::from(row.gpu.is_none());
            }
            times.sort_unstable();
            let n = times.len();
            let median = (times[n / 2 - 1] + times[n / 2]) / 2;
            let p95 = times[(95 * n).div_ceil(100) - 1];
            let max = times[n - 1];
            println!("v1\tsummary\t{kind}\t{n}\t{median}\t{p95}\t{max}\t{missing}");
        }
        Ok(())
    }
}

impl AppHandler for Script {
    fn started(&mut self, cx: &mut dyn HostContext, waker: Waker) {
        self.deadline = cx.clock().now() + LIMIT;
        self.input.started(cx, waker);
    }

    fn woken(&mut self, cx: &mut dyn HostContext) {
        self.input.woken(cx);
        if !self.expired(cx)
            && self.next.is_some_and(|next| cx.clock().now() >= next)
            && let Err(error) = self.step(cx)
        {
            self.input.fail(error);
            cx.exit();
        }
    }

    fn idle(&mut self, cx: &mut dyn HostContext) -> Option<Duration> {
        let wake = self.input.idle(cx);
        if self.expired(cx) {
            return None;
        }
        Some(
            self.deadline
                .min(self.next.unwrap_or(self.deadline))
                .min(wake.unwrap_or(self.deadline)),
        )
    }

    fn surface_changed(&mut self, cx: &mut dyn HostContext, surface: SurfaceId, info: SurfaceInfo) {
        match self.window.changed(surface, info, self.sent > 0) {
            Ok(true) if self.next.is_some() => self.next = Some(cx.clock().now() + SETTLE),
            Ok(_) => {}
            Err(error) => {
                self.input.fail(error);
                cx.exit();
            }
        }
        self.input.surface_changed(cx, surface, info);
    }

    fn surface_lost(&mut self, cx: &mut dyn HostContext, surface: SurfaceId, loss: SurfaceLoss) {
        if self.result.borrow().is_none() {
            self.input.fail("window lost during the run");
            cx.exit();
        }
        self.input.surface_lost(cx, surface, loss);
    }

    fn event(&mut self, cx: &mut dyn HostContext, event: HostEvent) {
        match event {
            HostEvent::TextInput { .. }
            | HostEvent::Key { .. }
            | HostEvent::PointerWheel { .. } => {}
            _ => self.input.event(cx, event),
        }
    }

    fn frame(
        &mut self,
        cx: &mut dyn HostContext,
        surface: SurfaceId,
        target: Target<'_>,
        time: Duration,
    ) {
        self.input.frame(cx, surface, target, time);
        let end = cx.clock().now();
        let Some(stages) = self.stages.take() else {
            return;
        };
        let doc = self.input.document();
        if !doc.has_glyphs() {
            self.input.fail("no glyphs on the first visible line");
            cx.exit();
            return;
        }
        let wait = self.renderer.waited();
        for row in self.pairs.submitted(doc.drawn(), end) {
            row.stages = stages;
            row.wait = wait;
        }
        self.next.get_or_insert(end + SETTLE);
    }
}

fn main() -> Result<(), Report> {
    Script::load("start")?;
    let gpu = artic_vello::Renderer::with_settings(Settings::default().with_gpu_timing(true))?;
    let adapter = gpu.adapter_info();
    println!(
        "v1\tadapter\t{:?}\t{:?}\t{:?}\t{:?}",
        adapter.name, adapter.backend, adapter.driver, adapter.driver_info
    );
    println!("v1\tgpu_timing\t{}", gpu.gpu_timing());
    if !gpu.gpu_timing() {
        eprintln!(
            "GPU timing unavailable. Hidden frames cannot be ruled out. Confirm the window stayed visible."
        );
    }
    let renderer = Shared(Rc::new(RefCell::new(gpu)));
    let result = Rc::new(RefCell::new(None));
    let output = Rc::clone(&result);
    run(
        artic_winit::Host::new()?,
        renderer.clone(),
        Document::for_benchmark(),
        move |input| Script::new(input, renderer, output),
    )?;
    let rows = result
        .take()
        .ok_or_else(|| io::Error::other("benchmark ended early"))?;
    Script::report(&rows)?;
    Ok(())
}
