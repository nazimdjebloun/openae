//! Prints the usage limits read for each provider on this machine:
//! `cargo run -p agent-usage --example read`.

fn main() {
    for provider in agent_usage::Provider::ALL {
        match agent_usage::read(provider) {
            Ok(reading) => {
                println!("{}:", reading.provider.name());
                for window in &reading.windows {
                    println!(
                        "  {:<16} {:>5.1}%  resets {:?}",
                        window.label, window.used_percent, window.resets_at
                    );
                }
            }
            Err(error) => println!("{}: {error}", provider.name()),
        }
    }
}
