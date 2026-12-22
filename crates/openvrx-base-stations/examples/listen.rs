//! Lists the base stations this PC's Bluetooth hears, and what is known
//! about them.  Sends them nothing.
//!
//! `cargo run -p openvrx-base-stations --example listen`

use std::time::Duration;

use openvrx_base_stations::bluetooth;
use openvrx_base_stations::{Known, Model};

fn main() {
    if let Some(problem) = bluetooth::problem() {
        println!("Base stations can't be reached: {problem}");
        return;
    }
    let known: Known = std::env::args()
        .nth(1)
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    println!("Listening for 8 s…");
    match bluetooth::scan(Duration::from_secs(8), &|_| false) {
        Ok(heard) if heard.is_empty() => println!("No base station was heard."),
        Ok(heard) => {
            for h in heard {
                let model = Model::from_name(&h.name).map_or("?", Model::label);
                let id = match model {
                    "1.0" => known.id_for(&h.name).map_or("ID not known yet".to_owned(), |id| format!("ID {id}")),
                    _ => String::new(),
                };
                println!("{}  base station {model}  {id}", h.name);
            }
        }
        Err(error) => println!("Listening failed: {error}"),
    }
}
