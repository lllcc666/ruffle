use naga::valid::{Capabilities, ValidationFlags, Validator};

fn main() {
    let source_dir = std::env::args_os().nth(1).map(std::path::PathBuf::from)
        .expect("Pass the patched Ruffle source directory as the first argument");
    let common = std::fs::read_to_string(source_dir.join("render/wgpu/shaders/common.wgsl"))
        .expect("Cannot read Ruffle common.wgsl");
    let shader = std::fs::read_to_string(source_dir.join("render/wgpu/shaders/blend/hardlight.wgsl"))
        .expect("Cannot read Ruffle hardlight.wgsl");
    println!("Ruffle shader source: {}", source_dir.display());
    let source = format!("{common}\nconst max_transforms = 16;\n{shader}");
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|e| panic!("WGSL parse failed: {}", e.emit_to_string(&source)));
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .expect("WGSL validation failed");
    println!("HardLight WGSL parsed and validated by Naga");
}
