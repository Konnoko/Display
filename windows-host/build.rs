use std::env;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=assets/kokodisplay.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico_path = Path::new("assets/kokodisplay.ico");
        if ico_path.exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon(ico_path.to_str().expect("Invalid icon path"));
            let _ = res.compile();
        }
    }
}
