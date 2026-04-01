use booldock::error::Result;

pub fn execute(id: &str) -> Result<()> {
    booldock::container::remove(id)?;
    println!("{id}");
    Ok(())
}
