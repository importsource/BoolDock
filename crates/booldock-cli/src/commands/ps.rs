use booldock::error::Result;

pub fn execute() -> Result<()> {
    let containers = booldock::container::list_all()?;

    // Print header
    println!(
        "{:<14} {:<10} {:<8} {:<20} {}",
        "CONTAINER ID", "STATUS", "PID", "HOSTNAME", "COMMAND"
    );

    for c in &containers {
        let pid_str = c
            .pid
            .map(|p| p.to_string())
            .unwrap_or_else(|| "-".to_string());
        let cmd = c.command.join(" ");
        println!(
            "{:<14} {:<10} {:<8} {:<20} {}",
            c.id, c.status, pid_str, c.hostname, cmd
        );
    }

    if containers.is_empty() {
        // No containers — header is still printed, which is fine
    }

    Ok(())
}
