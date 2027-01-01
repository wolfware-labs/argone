use artic::render::{
    Command, PhysicalSize, RenderError, Renderer, Scene, SceneItem, SurfaceId, SurfaceView, Target,
    TargetKind,
};
use artic_draw::{Document, Input, run};
use artic_platform::{
    AppHandler, Clock, Code, DisplayId, Host, HostContext, HostEvent, Key, KeyState, KeyValue,
    NamedKey, PointerWheel, SurfaceInfo, TextInput, Waker, WheelDelta,
};
use std::convert::Infallible;
use std::sync::Mutex;
use std::time::Duration;

static APP: Mutex<()> = Mutex::new(());
const SURFACE: SurfaceId = SurfaceId::new(1);

#[derive(Default)]
struct Context {
    requests: usize,
}

impl HostContext for Context {
    fn request_frame(&mut self, surface: SurfaceId) {
        assert_eq!(surface, SURFACE);
        self.requests += 1;
    }

    fn exit(&mut self) {}

    fn clock(&self) -> Clock {
        Clock::frozen()
    }
}

impl Context {
    fn start(app: &mut impl AppHandler) -> Self {
        let mut cx = Self::default();
        app.started(&mut cx, Waker::new(|| {}));
        app.surface_changed(
            &mut cx,
            SURFACE,
            SurfaceInfo {
                size: PhysicalSize::new(1280, 800),
                scale: 1.0,
                display: DisplayId::new(1),
                refresh_rate: Some(60.0),
            },
        );
        cx.draw(app);
        cx
    }

    fn draw(&mut self, app: &mut impl AppHandler) -> Vec<SceneItem> {
        assert!(self.requests > 0, "no frame requested");
        self.requests = 0;
        let mut items = Vec::new();
        app.frame(self, SURFACE, Target::Custom(&mut items), Duration::ZERO);
        items
    }

    fn text(&mut self, app: &mut Input<Blank>, text: &str) {
        app.event(
            self,
            HostEvent::TextInput {
                surface: SURFACE,
                text: TextInput { text: text.into() },
            },
        );
    }

    fn key(&mut self, app: &mut Input<Blank>, name: NamedKey) {
        app.event(
            self,
            HostEvent::Key {
                surface: SURFACE,
                key: Key {
                    logical: KeyValue::Named(name),
                    physical: if name == NamedKey::Enter {
                        Code::Enter
                    } else {
                        Code::Backspace
                    },
                    state: KeyState::Down,
                    repeat: false,
                    modifiers: Default::default(),
                },
            },
        );
    }

    fn scroll(&mut self, app: &mut Input<Blank>, lines: f32) {
        app.event(
            self,
            HostEvent::PointerWheel {
                surface: SURFACE,
                wheel: PointerWheel {
                    delta: WheelDelta::Lines { x: 0.0, y: lines },
                    position: Default::default(),
                    modifiers: Default::default(),
                },
            },
        );
    }
}

struct OneFrame;

impl Host for OneFrame {
    type Error = Infallible;

    fn targets(&self) -> TargetKind {
        TargetKind::Custom
    }

    fn run(self, mut app: impl AppHandler + 'static) -> Result<(), Self::Error> {
        Context::start(&mut app);
        Ok(())
    }
}

struct Blank {
    fail: bool,
}

impl Renderer for Blank {
    fn accepts(&self, kind: TargetKind) -> bool {
        kind == TargetKind::Custom
    }

    fn render(&mut self, scene: &Scene, surface: SurfaceView<'_>) -> Result<(), RenderError> {
        if self.fail {
            return Err(RenderError::Backend(
                std::io::Error::other("broken frame").into(),
            ));
        }
        let Target::Custom(target) = surface.target else {
            panic!("expected a headless surface");
        };
        target
            .downcast_mut::<Vec<SceneItem>>()
            .unwrap()
            .extend_from_slice(scene.items());
        Ok(())
    }
}

fn caret_x(scene: &[SceneItem]) -> f32 {
    let mut lines = 0;
    let mut caret = None;
    for item in scene {
        let SceneItem::Fragment(fragment) = item else {
            continue;
        };
        for command in fragment.commands() {
            match command {
                Command::Text { origin, .. } => {
                    assert_eq!(origin.y, lines as f32 * 20.0);
                    lines += 1;
                }
                Command::Fill { shape, .. } if shape.bounds().height == 20.0 => {
                    caret = Some(shape.bounds());
                }
                _ => {}
            }
        }
    }
    assert_eq!(lines, 40);
    let caret = caret.expect("the edited line should show the caret");
    assert_eq!(caret.y, 0.0);
    caret.x
}

#[test]
fn typing_is_drawn() {
    let _app = APP.lock().unwrap_or_else(|e| e.into_inner());
    let mut input = Input::new(Blank { fail: false }, Document::default());
    let mut cx = Context::start(&mut input);
    let mut type_and_draw = |text: &str, expected: &str, revision: u64| {
        cx.text(&mut input, text);
        assert_eq!(input.document().lines()[0], expected);
        assert_eq!(input.document().drawn(), revision - 1);
        let scene = cx.draw(&mut input);
        assert_eq!(input.document().drawn(), revision);
        assert_eq!(input.document().lines()[0], expected);
        assert!(
            input.document().has_glyphs(),
            "install a monospace font for the drawing test"
        );
        caret_x(&scene)
    };

    let first = type_and_draw(
        "x",
        "x// step 00000: read the next record and keep its offset",
        1,
    );
    assert!(first > 0.0);
    let second = type_and_draw(
        "é",
        "xé// step 00000: read the next record and keep its offset",
        2,
    );
    assert_eq!(second, 2.0 * first);
}

#[test]
fn backspace_and_enter_edit_lines() {
    let _app = APP.lock().unwrap_or_else(|e| e.into_inner());
    let mut input = Input::new(Blank { fail: false }, Document::default());
    let mut cx = Context::start(&mut input);
    cx.key(&mut input, NamedKey::Backspace);
    assert_eq!(input.document().revision(), 0);
    cx.text(&mut input, "xé");
    cx.key(&mut input, NamedKey::Backspace);
    cx.key(&mut input, NamedKey::Enter);
    assert_eq!(input.document().lines().len(), 10_001);
    assert_eq!(input.document().lines()[0], "x");
    assert_eq!(
        input.document().lines()[1],
        "// step 00000: read the next record and keep its offset"
    );
    cx.key(&mut input, NamedKey::Backspace);
    assert_eq!(input.document().lines().len(), 10_000);
    assert_eq!(
        input.document().lines()[0],
        "x// step 00000: read the next record and keep its offset"
    );
    cx.draw(&mut input);
    assert_eq!(input.document().drawn(), 4);
}

#[test]
fn wheel_reaches_every_line() {
    let _app = APP.lock().unwrap_or_else(|e| e.into_inner());
    let mut input = Input::new(Blank { fail: false }, Document::default());
    let mut cx = Context::start(&mut input);
    cx.scroll(&mut input, -20.0);
    assert_eq!(input.document().revision(), 0);
    for step in 1..=500 {
        cx.scroll(&mut input, 20.0);
        assert_eq!(input.document().first(), (step * 20).min(9999));
        cx.draw(&mut input);
        assert_eq!(input.document().drawn(), step as u64);
    }
    cx.scroll(&mut input, 20.0);
    assert_eq!(input.document().first(), 9999);
    assert_eq!(input.document().revision(), 500);
}

#[test]
fn cache_keeps_visible_lines_only() {
    let _app = APP.lock().unwrap_or_else(|e| e.into_inner());
    let mut input = Input::new(Blank { fail: false }, Document::default());
    let mut cx = Context::start(&mut input);
    assert_eq!(input.document().cached(), 40);
    for _ in 0..249 {
        cx.scroll(&mut input, 40.0);
        cx.draw(&mut input);
        assert_eq!(input.document().cached(), 40);
    }
    cx.scroll(&mut input, 39.0);
    cx.draw(&mut input);
    assert_eq!(input.document().cached(), 1);
}

#[test]
fn a_failed_frame_is_returned() {
    let _app = APP.lock().unwrap_or_else(|e| e.into_inner());
    let err = run(OneFrame, Blank { fail: true }, Document::default(), |app| {
        app
    })
    .unwrap_err();
    assert!(err.to_string().contains("broken frame"), "{err}");
}

#[test]
fn pixel_wheel_accumulates_device_pixels_at_display_scale() {
    let _app = APP.lock().unwrap_or_else(|e| e.into_inner());
    let mut input = Input::new(Blank { fail: false }, Document::default());
    let mut cx = Context::start(&mut input);
    input.surface_changed(
        &mut cx,
        SURFACE,
        SurfaceInfo {
            size: PhysicalSize::new(2560, 1600),
            scale: 2.0,
            display: DisplayId::new(1),
            refresh_rate: Some(60.0),
        },
    );
    cx.draw(&mut input);
    for first in [0, 1] {
        input.event(
            &mut cx,
            HostEvent::PointerWheel {
                surface: SURFACE,
                wheel: PointerWheel {
                    delta: WheelDelta::Pixels { x: 0.0, y: 20.0 },
                    position: Default::default(),
                    modifiers: Default::default(),
                },
            },
        );
        assert_eq!(input.document().first(), first);
    }
    cx.draw(&mut input);
    assert_eq!(input.document().drawn(), 1);
}
