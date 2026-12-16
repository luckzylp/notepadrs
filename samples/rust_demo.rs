//! A small demo file for NotepadRS — syntax highlighting, line numbers and the minimap.
use std::collections::HashMap;
use std::fmt;

/// Configuration for the demo service.
#[derive(Debug, Clone)]
pub struct Config {
    pub name: String,
    pub port: u16,
    pub retries: u32,
    pub verbose: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            name: "notepadrs-demo".to_string(),
            port: 8080,
            retries: 3,
            verbose: false,
        }
    }
}

#[derive(Debug)]
pub enum ServiceError {
    InvalidPort(u16),
    Timeout { seconds: u64 },
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServiceError::InvalidPort(p) => write!(f, "invalid port: {p}"),
            ServiceError::Timeout { seconds } => write!(f, "timed out after {seconds}s"),
        }
    }
}

/// Run the demo workload. Returns a map of metrics on success.
pub fn run(config: &Config) -> Result<HashMap<String, u64>, ServiceError> {
    if config.port < 1024 {
        return Err(ServiceError::InvalidPort(config.port));
    }
    let mut metrics = HashMap::new();
    let mut total: u64 = 0;
    for attempt in 0..config.retries.max(1) {
        let value = (attempt as u64 + 1) * 42;
        total += value;
        if config.verbose {
            println!("attempt {attempt}: value = {value}, total = {total}");
        }
    }
    metrics.insert("total".to_string(), total);
    metrics.insert("retries".to_string(), config.retries as u64);
    Ok(metrics)
}

fn main() {
    let config = Config::default();
    match run(&config) {
        Ok(metrics) => {
            for (key, value) in &metrics {
                println!("{key:>10}: {value}");
            }
        }
        Err(err) => eprintln!("error: {err}"),
    }
    // A few extra lines so the minimap has something to show.
    let numbers: Vec<i32> = (1..=40).collect();
    let squares: Vec<i32> = numbers.iter().map(|n| n * n).collect();
    println!("sum of squares = {}", squares.iter().sum::<i32>());
}
