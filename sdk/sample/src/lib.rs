//! A plugin with one command.

use argone_plugin::{Caller, Commands};

struct Sample;

impl Commands for Sample {
    async fn run(_caller: Caller, command: String) -> Result<(), String> {
        match command.as_str() {
            "greet" => {
                println!("Hello from the sample plugin");
                Ok(())
            }
            _ => Err(format!("unknown command {command}")),
        }
    }
}

argone_plugin::commands!(Sample);
