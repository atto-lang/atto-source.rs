#![forbid(unsafe_code)]
use atto_mobile_effect_fence_reference::{call_with_hook, Command};
use std::path::Path;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 8 { std::process::exit(2); }
    let Ok(domain) = a[2].parse::<u8>() else { std::process::exit(2) };
    let (Ok(generation), Ok(op), Ok(seq), Ok(delta), Ok(fault)) =
        (a[3].parse(), a[4].parse(), a[5].parse(), a[6].parse(), a[7].parse::<u8>())
        else { std::process::exit(2) };
    let r = call_with_hook(Path::new(&a[1]), Command { domain: [domain;16],
        generation, op, seq, delta }, |phase| {
            if phase == fault { std::process::exit(70 + i32::from(phase)); }
        });
    println!("{} {}", r.status, r.value.unwrap_or(123456789));
}
