//! The phone's seed build from a shell: `claysong-seed <game.nup> <out folder> [jobs] [progress file]`. Prints the
//! result's JSON; exits 0 when it is made, 1 otherwise.

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: claysong-seed <game.nup> <out folder> [jobs (1)] [progress file]");
        std::process::exit(2);
    }
    let jobs = a.get(2).and_then(|j| j.parse().ok()).unwrap_or(1);
    let (rc, json) = claysong_builder::run(&a[0], &a[1], jobs, a.get(3).map_or("", String::as_str));
    println!("{json}");
    std::process::exit(i32::from(rc != 0));
}
