//! An FBX's nodes (with parents) and animation stacks.
fn main() {
    let p = std::env::args().nth(1).unwrap();
    let scene = ufbx::load_file(&p, ufbx::LoadOpts::default()).map_err(|e| format!("{:?}", e.description)).unwrap();
    println!("unit {:?}, axes {:?}", scene.settings.unit_meters, scene.settings.axes);
    for n in scene.nodes.iter() {
        let par = n.parent.as_ref().map(|p| p.element.name.to_string()).unwrap_or_default();
        let t = &n.local_transform.translation;
        println!("node {} <- {} ({:.1},{:.1},{:.1})", n.element.name, par, t.x, t.y, t.z);
    }
    for s in scene.anim_stacks.iter() {
        println!("stack {} {:.2}..{:.2}", s.element.name, s.time_begin, s.time_end);
    }
}
