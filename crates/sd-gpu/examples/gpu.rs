//! Print this machine's GPU readings once a second, five times:
//! `cargo run -p sd-gpu --example gpu` (`-- --diagnose`: what the Windows
//! counters see).

fn main() {
    if std::env::args().any(|a| a == "--diagnose") {
        print!("{}", sd_gpu::diagnose());
        return;
    }
    let mut gpu = match sd_gpu::Gpu::open() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for _ in 0..5 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        match gpu.read() {
            Ok(r) => println!(
                "{}: busy {:?}%, memory {:?} of {:?} MiB",
                r.name,
                r.busy,
                r.used.map(|u| u >> 20),
                r.total.map(|t| t >> 20)
            ),
            Err(e) => println!("error: {e}"),
        }
    }
}
