/// Generate a 12-character hex container ID from a UUID v4.
pub fn generate_container_id() -> String {
    let id = uuid::Uuid::new_v4();
    // Take first 12 hex characters (6 bytes) from the UUID's hex representation
    id.simple().to_string()[..12].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_id_length() {
        let id = generate_container_id();
        assert_eq!(id.len(), 12);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_ids_are_unique() {
        let a = generate_container_id();
        let b = generate_container_id();
        assert_ne!(a, b);
    }
}
