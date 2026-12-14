use serde::{Deserialize, Serialize};

/// A person's role inside one shop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Owner,
    Manager,
    Staff,
}

/// Something a role may or may not be allowed to do in a shop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    ViewShop,
    EditShop,
    ManageMembers,
}

impl Role {
    pub fn can(self, p: Permission) -> bool {
        use Permission::*;
        use Role::*;
        match (self, p) {
            (_, ViewShop) => true,
            (Owner | Manager, EditShop) => true,
            (Owner, ManageMembers) => true,
            (Staff, EditShop) | (Manager | Staff, ManageMembers) => false,
        }
    }

    /// The value stored in the `shop_members.role` column.
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Manager => "manager",
            Role::Staff => "staff",
        }
    }

    pub fn from_db(s: &str) -> Option<Role> {
        match s {
            "owner" => Some(Role::Owner),
            "manager" => Some(Role::Manager),
            "staff" => Some(Role::Staff),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Permission, Role};

    #[test]
    fn permission_matrix() {
        use Permission::*;
        use Role::*;
        assert!(Owner.can(ViewShop) && Owner.can(EditShop) && Owner.can(ManageMembers));
        assert!(Manager.can(ViewShop) && Manager.can(EditShop) && !Manager.can(ManageMembers));
        assert!(Staff.can(ViewShop) && !Staff.can(EditShop) && !Staff.can(ManageMembers));
    }

    #[test]
    fn role_db_round_trip() {
        for r in [Role::Owner, Role::Manager, Role::Staff] {
            assert_eq!(Role::from_db(r.as_str()), Some(r));
        }
        assert_eq!(Role::from_db("admin"), None);
    }
}
