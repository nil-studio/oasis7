use super::{Decision::*, Listing, Request, ResourceKind::Data, Rule, admit};

#[test]
fn market_purchase_checks_seller_before_funds_and_preserves_legacy_listing() {
    let listing = Listing {
        order_id: 0,
        seller_agent_id: "seller".into(),
        price_kind: Data,
        price_amount: -1,
        listed_at: 0,
    };
    let buy = |buyer, row, exists| {
        admit(
            Request::Buy(buyer, row),
            &mut (),
            |_, seller| {
                assert_eq!(seller, "seller");
                assert_ne!(seller, buyer);
                Ok::<_, ()>(exists)
            },
            |_| panic!("purchase checked artifact"),
            |_| panic!("purchase checked owner"),
            |_| {
                assert!(exists);
                Ok(false)
            },
            |_, kind| {
                assert_eq!(kind, Data);
                Ok(0)
            },
        )
        .unwrap()
    };
    assert!(matches!(
        buy("buyer", None, false),
        Denied(Rule::MissingListing)
    ));
    assert!(matches!(
        buy("seller", Some(&listing), false),
        Denied(Rule::OwnListing)
    ));
    assert!(matches!(
        buy("buyer", Some(&listing), false),
        MissingSeller("seller")
    ));
    assert!(matches!(buy("buyer", Some(&listing), true), Buy(row) if std::ptr::eq(row, &listing)));
}

#[test]
fn market_bid_stops_at_first_denial_or_read_failure() {
    let bid = |present, owner, locked, funds| {
        admit(
            Request::Bid("bidder", Data, 7),
            &mut (),
            |_, _| panic!("bid read seller"),
            |_| Ok(present),
            |_| {
                assert!(present);
                owner
            },
            |_| {
                assert_eq!(owner, Ok(Some("seller")));
                Ok(locked)
            },
            |_, kind| {
                assert!(!locked);
                assert_eq!(kind, Data);
                Ok(funds)
            },
        )
    };
    let seller = Ok(Some("seller"));
    assert!(matches!(
        bid(false, seller, false, 7),
        Ok(Denied(Rule::MissingArtifact))
    ));
    assert!(matches!(bid(true, Err("read"), false, 7), Err("read")));
    assert!(matches!(
        bid(true, Ok(None), false, 7),
        Ok(Denied(Rule::MissingOwner))
    ));
    assert!(matches!(
        bid(true, Ok(Some("bidder")), false, 7),
        Ok(Denied(Rule::OwnArtifact))
    ));
    assert!(matches!(
        bid(true, seller, true, 0),
        Ok(Denied(Rule::PioneerLease))
    ));
    assert!(matches!(
        bid(true, seller, false, 6),
        Ok(Insufficient {
            kind: Data,
            requested: 7,
            available: 6
        })
    ));
    assert!(matches!(bid(true, seller, false, 7), Ok(Bid(Data, 7))));
}

#[test]
fn market_denial_preserves_paid_format_writes() {
    let measure = |args: std::fmt::Arguments<'_>| {
        let mut charges = vec![];
        crate::world::paid_diagnostic::measure(
            args,
            |work, bytes| {
                charges.push((work, bytes));
                Ok(())
            },
            "market",
        )
        .unwrap();
        (args.to_string(), charges)
    };
    let label = "place module artifact bid";
    let (actor, key) = ("投标人", "asset");
    assert_eq!(
        Rule::OwnArtifact.with_note(actor, key, measure),
        measure(format_args!(
            "{label} rejected: bidder {actor} already owns {key}"
        ))
    );
}
