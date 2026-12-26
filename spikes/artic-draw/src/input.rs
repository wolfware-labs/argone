use crate::{
    Document,
    editor::{Editor, HEIGHT, ROW_HEIGHT, WIDTH},
};
use artic::element::{Application, Desktop, Surface};
use artic::render::{Renderer, SurfaceId, Target};
use artic::{Property, UiTree};
use artic_platform::{
    AppHandler, Hooks, HostContext, HostEvent, KeyState, KeyValue, NamedKey, Runner, SurfaceInfo,
    SurfaceLoss, Waker, WheelDelta,
};
use std::cell::{Ref, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Apply input before the runner checks for layout changes.
pub struct Input<R> {
    runner: Runner<R>,
    document: Rc<RefCell<Document>>,
    revision: Property<u64>,
    scale: f32,
    fraction: f32,
    pub(crate) failure: Rc<RefCell<Option<String>>>,
}

impl<R: Renderer> Input<R> {
    /// Build a single surface with the editor as its only child.
    pub fn new(renderer: R, document: Document) -> Self {
        let mut tree = UiTree::new();
        let document = Rc::new(RefCell::new(document));
        let editor = Editor::new(Rc::clone(&document)).build(&mut tree);
        let revision = editor.get(&tree).revision;
        let surface = Surface::new()
            .title("Argone drawing spike")
            .child(editor)
            .build(&mut tree);
        Desktop::set_width(&mut tree, surface.id(), Some(WIDTH));
        Desktop::set_height(&mut tree, surface.id(), Some(HEIGHT));
        let app = Application::new().surfaces([surface]).build(&mut tree);
        let runner = Runner::new(
            tree,
            renderer,
            Box::new(artic_text::Engine::system()),
            app.id(),
        );
        Self {
            runner,
            document,
            revision,
            scale: 1.0,
            fraction: 0.0,
            failure: Rc::default(),
        }
    }

    /// Borrow the current file and drawing state between host callbacks.
    pub fn document(&self) -> Ref<'_, Document> {
        self.document.borrow()
    }

    /// Attach frame or error observers to the runner.
    pub fn hooks(&mut self) -> &mut Hooks {
        self.runner.hooks()
    }

    /// Keep the first failure for the caller of the host loop.
    pub fn fail(&self, error: impl ToString) {
        self.failure
            .borrow_mut()
            .get_or_insert_with(|| error.to_string());
    }

    /// Has the runner or script reported a failure?
    pub fn failed(&self) -> bool {
        self.failure.borrow().is_some()
    }

    fn apply(&mut self, event: &HostEvent) {
        let mut doc = self.document.borrow_mut();
        let changed = match event {
            HostEvent::TextInput { text, .. } => doc.insert(&text.text),
            HostEvent::Key { key, .. } if key.state == KeyState::Down => match key.logical {
                KeyValue::Named(NamedKey::Backspace) => doc.backspace(),
                KeyValue::Named(NamedKey::Enter) => doc.enter(),
                _ => false,
            },
            HostEvent::PointerWheel { wheel, .. } => {
                let distance = match wheel.delta {
                    WheelDelta::Lines { y, .. } => y,
                    WheelDelta::Pixels { y, .. } => y / (self.scale * ROW_HEIGHT),
                } + self.fraction;
                self.fraction = distance.fract();
                doc.scroll(distance as i32)
            }
            _ => false,
        };
        if changed {
            self.revision.set(doc.revision());
        }
    }
}

impl<R: Renderer> AppHandler for Input<R> {
    fn started(&mut self, cx: &mut dyn HostContext, waker: Waker) {
        self.runner.started(cx, waker);
    }

    fn woken(&mut self, cx: &mut dyn HostContext) {
        self.runner.woken(cx);
    }

    fn idle(&mut self, cx: &mut dyn HostContext) -> Option<Duration> {
        self.runner.idle(cx)
    }

    fn surface_changed(&mut self, cx: &mut dyn HostContext, surface: SurfaceId, info: SurfaceInfo) {
        self.scale = info.scale;
        self.runner.surface_changed(cx, surface, info);
    }

    fn surface_lost(&mut self, cx: &mut dyn HostContext, surface: SurfaceId, loss: SurfaceLoss) {
        self.runner.surface_lost(cx, surface, loss);
    }

    fn event(&mut self, cx: &mut dyn HostContext, event: HostEvent) {
        self.apply(&event);
        self.runner.event(cx, event);
    }

    fn frame(
        &mut self,
        cx: &mut dyn HostContext,
        surface: SurfaceId,
        target: Target<'_>,
        time: Duration,
    ) {
        self.runner.frame(cx, surface, target, time);
    }
}
