use super::*;

pub(super) fn populate_marketplace_field(
    writer: &mut FixtureWriteContext<'_>,
    owner: crate::incremental_module_marketplace::ModuleMarketplaceFieldV1,
    field: FieldDescriptor,
    issue: Option<FixtureIssue>,
) {
    use crate::incremental_module_marketplace::ModuleMarketplaceFieldV1 as Market;

    match owner {
        Market::VisualEntities => {
            let visual = marketplace_visual();
            let mut children = Vec::new();
            {
                writer.append_child(
                    field,
                    "entity_id",
                    MemberPayloadRefV1::Text(&visual.entity_id),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "module_id",
                    MemberPayloadRefV1::Text(&visual.module_id),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "kind",
                    MemberPayloadRefV1::Text(&visual.kind),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "label_present",
                    MemberPayloadRefV1::Bool(visual.label.is_some()),
                    &mut children,
                );
                if issue != Some(FixtureIssue::MissingModuleMarketplaceChild) {
                    writer.append_child(
                        field,
                        "label_text",
                        MemberPayloadRefV1::Text(visual.label.as_deref().unwrap()),
                        &mut children,
                    );
                }
                let anchor_kind = match &visual.anchor {
                    oasis7_agent_api::world_entity::ModuleVisualAnchor::Agent { agent_id } => {
                        writer.append_child(
                            field,
                            "anchor_agent_id",
                            MemberPayloadRefV1::Text(agent_id),
                            &mut children,
                        );
                        0
                    }
                    oasis7_agent_api::world_entity::ModuleVisualAnchor::Location {
                        location_id,
                    } => {
                        writer.append_child(
                            field,
                            "anchor_location_id",
                            MemberPayloadRefV1::Text(location_id),
                            &mut children,
                        );
                        1
                    }
                    oasis7_agent_api::world_entity::ModuleVisualAnchor::Absolute { pos } => {
                        writer.append_child(
                            field,
                            "anchor_x_cm",
                            MemberPayloadRefV1::I64(pos.x_cm),
                            &mut children,
                        );
                        writer.append_child(
                            field,
                            "anchor_y_cm",
                            MemberPayloadRefV1::I64(pos.y_cm),
                            &mut children,
                        );
                        writer.append_child(
                            field,
                            "anchor_z_cm",
                            MemberPayloadRefV1::I64(pos.z_cm),
                            &mut children,
                        );
                        2
                    }
                };
                writer.append_child(
                    field,
                    "anchor_kind",
                    MemberPayloadRefV1::U64(anchor_kind),
                    &mut children,
                );
                if issue == Some(FixtureIssue::UnknownModuleMarketplaceChild) {
                    writer.append_child(
                        field,
                        "unregistered_child",
                        MemberPayloadRefV1::Unit,
                        &mut children,
                    );
                }
                if issue == Some(FixtureIssue::WrongModuleMarketplaceKey) {
                    writer.finish_marketplace_record(owner, field, &17u64, children, None);
                } else {
                    writer.finish_marketplace_record(owner, field, "visual/雪", children, issue);
                }
            }
        }
        Market::ArtifactListings if issue == Some(FixtureIssue::WrongModuleMarketplaceCodec) => {
            writer.append_member(
                field,
                WorldFieldRecordKindV1::Entry,
                "listing/α",
                MemberPayloadRefV1::Text("wrong codec"),
            );
        }
        Market::ArtifactListings => {
            let listing = marketplace_listing();
            let mut children = Vec::new();
            {
                writer.append_child(
                    field,
                    "order_id",
                    MemberPayloadRefV1::U64(listing.order_id),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "seller_agent_id",
                    MemberPayloadRefV1::Text(&listing.seller_agent_id),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "price_kind",
                    MemberPayloadRefV1::U64(match listing.price_kind {
                        oasis7_agent_api::world_action::ResourceKind::Electricity => 0,
                        oasis7_agent_api::world_action::ResourceKind::Data => 1,
                    }),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "price_amount",
                    MemberPayloadRefV1::I64(listing.price_amount),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "listed_at",
                    MemberPayloadRefV1::U64(listing.listed_at),
                    &mut children,
                );
                writer.finish_marketplace_record(owner, field, "listing/α", children, issue);
            }
        }
        Market::ArtifactBids => {
            let bids = marketplace_bids();
            let mut children = Vec::new();
            {
                writer.append_child(
                    field,
                    "length",
                    MemberPayloadRefV1::U64(bids.len() as u64),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "next_bid_id",
                    MemberPayloadRefV1::U64(bids.len() as u64),
                    &mut children,
                );
                writer.append_child(
                    field,
                    "sequence_root_id",
                    MemberPayloadRefV1::U64(1),
                    &mut children,
                );
                for (ordinal, bid) in bids.iter().enumerate() {
                    let ordinal = ordinal as u64;
                    let bid_id = ordinal;
                    let bid_key = ("bid", bid_id);
                    let mut index_fields = if ordinal == 0 {
                        [u64::MAX, u64::MAX, 0, 0, 0, 0, 1]
                    } else {
                        [0, u64::MAX, 1, 1, 0, 0, u64::MAX]
                    };
                    if issue == Some(FixtureIssue::InvalidModuleBidParentLink) && ordinal == 0 {
                        index_fields[6] = u64::MAX;
                    }
                    if issue == Some(FixtureIssue::SharedModuleBidChild) && ordinal == 1 {
                        index_fields = [0, 0, 1, 1, 1, 1, u64::MAX];
                    }
                    if issue == Some(FixtureIssue::ModuleBidChildCycle) {
                        index_fields = if ordinal == 0 {
                            [u64::MAX, 1, 0, 0, 2, 2, 1]
                        } else {
                            [0, u64::MAX, 1, 1, 0, 0, 0]
                        };
                    }
                    writer.append_child(
                        field,
                        &(bid_key, "index_node"),
                        MemberPayloadRefV1::FixedU64x7(index_fields),
                        &mut children,
                    );
                    writer.append_child(
                        field,
                        &(bid_key, "present"),
                        MemberPayloadRefV1::Unit,
                        &mut children,
                    );
                    writer.append_child(
                        field,
                        &(bid_key, "order_id"),
                        MemberPayloadRefV1::U64(bid.order_id),
                        &mut children,
                    );
                    writer.append_child(
                        field,
                        &(bid_key, "bidder_agent_id"),
                        MemberPayloadRefV1::Text(&bid.bidder_agent_id),
                        &mut children,
                    );
                    writer.append_child(
                        field,
                        &(bid_key, "price_kind"),
                        MemberPayloadRefV1::U64(match bid.price_kind {
                            oasis7_agent_api::world_action::ResourceKind::Electricity => 0,
                            oasis7_agent_api::world_action::ResourceKind::Data => 1,
                        }),
                        &mut children,
                    );
                    writer.append_child(
                        field,
                        &(bid_key, "price_amount"),
                        MemberPayloadRefV1::I64(bid.price_amount),
                        &mut children,
                    );
                    writer.append_child(
                        field,
                        &(bid_key, "bid_at"),
                        MemberPayloadRefV1::U64(bid.bid_at),
                        &mut children,
                    );
                }
                writer.finish_marketplace_bids_record(
                    owner, field, "bid-key", &bids, children, issue,
                );
            }
        }
    }
}
