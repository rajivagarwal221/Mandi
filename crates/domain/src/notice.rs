//! What people are told about in their inbox.

/// The kinds of notice. Stored by name, so never rename one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeKind {
    /// To the customer: a held order may now be paid for.
    OrderApproved,
    OrderOnTheWay,
    OrderDelivered,
    OrderCancelled,
    OrderExpired,
    /// To everyone who works at the shop.
    ShopOrderPaid,
    ShopOrderCancelled,
    /// Someone wants to be friends.
    FriendAsked,
    /// Two people became friends.
    FriendAdded,
}

impl NoticeKind {
    pub const ALL: [NoticeKind; 9] = [
        NoticeKind::OrderApproved,
        NoticeKind::OrderOnTheWay,
        NoticeKind::OrderDelivered,
        NoticeKind::OrderCancelled,
        NoticeKind::OrderExpired,
        NoticeKind::ShopOrderPaid,
        NoticeKind::ShopOrderCancelled,
        NoticeKind::FriendAsked,
        NoticeKind::FriendAdded,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NoticeKind::OrderApproved => "order_approved",
            NoticeKind::OrderOnTheWay => "order_on_the_way",
            NoticeKind::OrderDelivered => "order_delivered",
            NoticeKind::OrderCancelled => "order_cancelled",
            NoticeKind::OrderExpired => "order_expired",
            NoticeKind::ShopOrderPaid => "shop_order_paid",
            NoticeKind::ShopOrderCancelled => "shop_order_cancelled",
            NoticeKind::FriendAsked => "friend_asked",
            NoticeKind::FriendAdded => "friend_added",
        }
    }

    pub fn parse(s: &str) -> Option<NoticeKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[cfg(test)]
mod tests {
    use super::NoticeKind;

    #[test]
    fn every_kind_has_its_own_name() {
        for k in NoticeKind::ALL {
            assert_eq!(NoticeKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(NoticeKind::parse("account_flagged"), None);
    }
}
