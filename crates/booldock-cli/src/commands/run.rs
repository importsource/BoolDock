use booldock::config::ContainerConfig;
use booldock::error::Result;
use std::path::PathBuf;

pub fn execute(
    rootfs: String,
    command: Vec<String>,
    memory: Option<String>,
    cpus: Option<String>,
    hostname: String,
) -> Result<()> {
    let rootfs_path = PathBuf::from(&rootfs);
    let mut config = ContainerConfig::new(rootfs_path, command);
    config.hostname = hostname;

    if let Some(mem) = memory {
        config.memory_limit = Some(parse_memory(&mem)?);
    }
    if let Some(cpu) = cpus {
        config.cpu_limit = Some(parse_cpu(&cpu)?);
    }

    let id = booldock::container::create_and_run(&config)?;
    println!("{id}");
    Ok(())
}

/// Parse a memory string like "100m", "1g", "512k" into bytes.
fn parse_memory(s: &str) -> Result<u64> {
    let s = s.trim().to_lowercase();
    let (num_str, multiplier) = if let Some(n) = s.strip_suffix('g') {
        (n, 1024 * 1024 * 1024u64)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 1024 * 1024u64)
    } else if let Some(n) = s.strip_suffix('k') {
        (n, 1024u64)
    } else {
        (s.as_str(), 1u64)
    };

    let num: u64 = num_str
        .parse()
        .map_err(|_| booldock::error::BoolDockError::InvalidMemoryLimit(s.clone()))?;

    Ok(num * multiplier)
}

/// Parse a CPU string like "0.5", "2" into a fraction.
fn parse_cpu(s: &str) -> Result<f64> {
    let val: f64 = s
        .trim()
        .parse()
        .map_err(|_| booldock::error::BoolDockError::InvalidCpuLimit(s.to_string()))?;

    if val <= 0.0 {
        return Err(booldock::error::BoolDockError::InvalidCpuLimit(
            s.to_string(),
        ));
    }

    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_memory() {
        assert_eq!(parse_memory("100m").unwrap(), 100 * 1024 * 1024);
        assert_eq!(parse_memory("1g").unwrap(), 1024 * 1024 * 1024);
        assert_eq!(parse_memory("512k").unwrap(), 512 * 1024);
        assert_eq!(parse_memory("1048576").unwrap(), 1048576);
    }

    #[test]
    fn test_parse_cpu() {
        assert!((parse_cpu("0.5").unwrap() - 0.5).abs() < f64::EPSILON);
        assert!((parse_cpu("2").unwrap() - 2.0).abs() < f64::EPSILON);
        assert!(parse_cpu("0").is_err());
        assert!(parse_cpu("-1").is_err());
        assert!(parse_cpu("abc").is_err());
    }
}
