use embedinator::{Icon, ResourceBuilder};

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");

    // The ICO contains a single 256×256 RGBA PNG after its header and directory entry.
    let ico = include_bytes!("assets/app.ico");
    let png = Icon::from_png_bytes(ico[6 + 16..].to_vec());
    ResourceBuilder::from_env()
        .add_string("ProductName", "WinTools")
        .add_icon(1, png)
        .finish();
}
