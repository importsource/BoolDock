use booldock::error::Result;

pub fn execute(id: &str) -> Result<()> {
    booldock::container::stop(id)?;
    println!("{id}");
    Ok(())
}
