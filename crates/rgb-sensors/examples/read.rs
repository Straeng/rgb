//! Prints usage and every sensor a few times: cargo run -p rgb-sensors --example read

fn main() {
    println!("CPU and motherboard access: {:?}\n", rgb_sensors::access());
    let readings = rgb_sensors::watch(std::time::Duration::from_secs(1));
    let usage = rgb_sensors::watch_usage(std::time::Duration::from_secs(1));
    for batch in readings.iter().take(3) {
        for r in batch {
            println!("{:6.1}  {:<36} {}", r.celsius, r.name, r.id);
        }
        println!("{:?}\n", usage.recv());
    }
}
