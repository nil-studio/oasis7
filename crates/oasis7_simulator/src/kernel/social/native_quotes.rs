use super::{
    RejectReason, ResourceOwner, ResourceStock, SocialAdjudicationDecision, SocialFactImpactQuote,
    SocialQuoteView, WorldKernel,
};
use std::borrow::Cow;

impl WorldKernel {
    pub(super) fn social_quotes<'a>(
        &'a self,
    ) -> SocialQuoteView<'a, impl Fn(&ResourceOwner) -> Option<Cow<'a, ResourceStock>>> {
        SocialQuoteView::new(Some(&self.model), move |owner| {
            self.owner_stock(owner).map(Cow::Borrowed)
        })
    }

    pub fn quote_adjudicate_social_fact(
        &self,
        adjudicator: &ResourceOwner,
        fact_id: u64,
        decision: SocialAdjudicationDecision,
        notes: &str,
    ) -> Result<SocialFactImpactQuote, RejectReason> {
        self.social_quotes()
            .quote_adjudicate_social_fact(adjudicator, fact_id, decision, notes)
    }

    pub fn quote_revoke_social_fact(
        &self,
        actor: &ResourceOwner,
        fact_id: u64,
        reason: &str,
    ) -> Result<SocialFactImpactQuote, RejectReason> {
        self.social_quotes()
            .quote_revoke_social_fact(actor, fact_id, reason)
    }

    #[expect(clippy::too_many_arguments, reason = "stable social seam")]
    pub fn quote_declare_social_edge(
        &self,
        declarer: &ResourceOwner,
        schema_id: &str,
        relation_kind: &str,
        from: &ResourceOwner,
        to: &ResourceOwner,
        weight_bps: i64,
        backing_fact_ids: &[u64],
        ttl_ticks: Option<u64>,
    ) -> Result<SocialFactImpactQuote, RejectReason> {
        self.social_quotes().quote_declare_social_edge(
            declarer,
            schema_id,
            relation_kind,
            from,
            to,
            weight_bps,
            backing_fact_ids,
            ttl_ticks,
        )
    }
}
