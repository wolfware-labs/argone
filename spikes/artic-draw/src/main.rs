use artic_draw::{Document, run};

fn main() -> Result<(), artic::Report> {
    run(
        artic_winit::Host::new()?,
        artic_vello::Renderer::new()?,
        Document::default(),
        |input| input,
    )
}
