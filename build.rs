// Icono del .exe; GPUI usa el recurso 1 también en la ventana y la barra de tareas.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    embed_resource::compile("assets/icon.rc", embed_resource::NONE).manifest_optional().unwrap();
}
