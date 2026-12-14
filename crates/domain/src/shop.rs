use crate::DomainError;

const SHOP_NAME_MAX: usize = 80;

/// A shop's display name, trimmed, 1 to 80 characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopName(String);

impl ShopName {
    pub fn parse(raw: &str) -> Result<ShopName, DomainError> {
        let name = raw.trim();
        let len = name.chars().count();
        if (1..=SHOP_NAME_MAX).contains(&len) {
            Ok(ShopName(name.to_owned()))
        } else {
            Err(DomainError::InvalidShopName)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use crate::{DomainError, ShopName};

    #[test]
    fn shop_name_bounds() {
        assert_eq!(
            ShopName::parse("  Sidhi Florals ").unwrap().as_str(),
            "Sidhi Florals"
        );
        assert_eq!(
            ShopName::parse("   ").unwrap_err(),
            DomainError::InvalidShopName
        );
        assert_eq!(
            ShopName::parse(&"a".repeat(81)).unwrap_err(),
            DomainError::InvalidShopName
        );
    }
}
