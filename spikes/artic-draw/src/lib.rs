//! An isolated editor for measuring event-to-frame latency with artic.

mod document;
mod editor;
mod input;
mod pairs;
mod window;

pub use document::Document;
pub use input::Input;
pub use pairs::{Pairs, Row, summary};
pub use window::Window;

use artic::Report;
use artic::core::error::Chain;
use artic::render::Renderer;
use artic_platform::{AppHandler, Host};
use std::rc::Rc;

/// Run the editor and return the first application error or the host's error.
pub fn run<R: Renderer + 'static, A: AppHandler + 'static>(
    host: impl Host,
    renderer: R,
    document: Document,
    wrap: impl FnOnce(Input<R>) -> A,
) -> Result<(), Report> {
    let kind = host.targets();
    if !renderer.accepts(kind) {
        return Err(artic_platform::Error::Unsupported(kind).into());
    }
    let mut input = Input::new(renderer, document);
    let failure = Rc::clone(&input.failure);
    let first = Rc::clone(&failure);
    input.hooks().on_error(move |error| {
        first
            .borrow_mut()
            .get_or_insert_with(|| Chain(error).to_string());
    });
    let result = host.run(wrap(input));
    if let Some(error) = failure.take() {
        return Err(std::io::Error::other(error).into());
    }
    result?;
    Ok(())
}
