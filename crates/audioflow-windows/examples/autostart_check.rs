//! Round-trip check of the autostart registry entry. Refuses to run if an
//! AudioFlow entry already exists, and always leaves the registry as found.

#[cfg(windows)]
fn main() {
    use audioflow_windows::autostart as a;
    if let Some(existing) = a::current() {
        println!("ya existe una entrada de inicio: {existing} — no se toca");
        return;
    }
    a::set_enabled(true).expect("enable");
    let on = a::is_enabled();
    println!("registrado: {:?} -> is_enabled={on}", a::current());
    a::set_enabled(false).expect("disable");
    let off = a::current().is_none();
    println!("eliminado: {off}");
    println!(
        "{}",
        if on && off {
            "AUTOSTART OK"
        } else {
            "AUTOSTART FAILED"
        }
    );
}

#[cfg(not(windows))]
fn main() {}
