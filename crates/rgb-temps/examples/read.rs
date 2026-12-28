//! Prints every sensor a few times: cargo run -p rgb-temps --example read

fn main() {
    println!("CPU and motherboard access: {:?}\n", rgb_temps::access());
    let readings = rgb_temps::watch(std::time::Duration::from_secs(1));
    for batch in readings.iter().take(3) {
        for r in batch {
            println!("{:6.1}  {:<36} {}", r.celsius, r.name, r.id);
        }
        println!();
    }
}
