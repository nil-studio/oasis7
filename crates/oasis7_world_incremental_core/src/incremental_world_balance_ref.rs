use super::*;
/// Borrow original named contents, not account identity or business permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldBalanceRefV1<'a> {
    MainToken {
        account_id: &'a str,
        liquid_balance: u128,
        vested_balance: u128,
        restricted_starter_claim_balance: u128,
        restricted_fee_grant_balance: u128,
    },
    NodeAsset {
        node_id: &'a str,
        power_credit_balance: u64,
        total_minted_credits: u64,
        total_burned_credits: u64,
    },
}
impl<'a> From<&'a MainTokenAccountBalance> for WorldBalanceRefV1<'a> {
    fn from(value: &'a MainTokenAccountBalance) -> Self {
        let MainTokenAccountBalance {
            account_id,
            liquid_balance,
            vested_balance,
            restricted_starter_claim_balance,
            restricted_fee_grant_balance,
        } = value;
        Self::MainToken {
            account_id,
            liquid_balance: into_u128(*liquid_balance),
            vested_balance: into_u128(*vested_balance),
            restricted_starter_claim_balance: into_u128(*restricted_starter_claim_balance),
            restricted_fee_grant_balance: into_u128(*restricted_fee_grant_balance),
        }
    }
}
impl<'a> From<&'a NodeAssetBalance> for WorldBalanceRefV1<'a> {
    fn from(value: &'a NodeAssetBalance) -> Self {
        let NodeAssetBalance {
            node_id,
            power_credit_balance,
            total_minted_credits,
            total_burned_credits,
        } = value;
        Self::NodeAsset {
            node_id,
            power_credit_balance: *power_credit_balance,
            total_minted_credits: *total_minted_credits,
            total_burned_credits: *total_burned_credits,
        }
    }
}
impl<'a> WorldBalanceRefV1<'a> {
    pub fn field(self) -> WorldBalanceFieldV1 {
        match self {
            Self::MainToken { .. } => WorldBalanceFieldV1::MainToken,
            Self::NodeAsset { .. } => WorldBalanceFieldV1::NodeAsset,
        }
    }
    pub(super) fn identity(&self) -> &'a str {
        match self {
            Self::MainToken { account_id, .. } => account_id,
            Self::NodeAsset { node_id, .. } => node_id,
        }
    }
    pub(super) fn payload(self) -> MemberPayloadRefV1<'a> {
        match self {
            Self::MainToken {
                account_id,
                liquid_balance,
                vested_balance,
                restricted_starter_claim_balance,
                restricted_fee_grant_balance,
            } => MemberPayloadRefV1::IdentityU128Quad {
                identity: account_id,
                amounts: [
                    liquid_balance,
                    vested_balance,
                    restricted_starter_claim_balance,
                    restricted_fee_grant_balance,
                ],
            },
            Self::NodeAsset {
                node_id,
                power_credit_balance,
                total_minted_credits,
                total_burned_credits,
            } => MemberPayloadRefV1::IdentityU64Triple {
                identity: node_id,
                amounts: [
                    power_credit_balance,
                    total_minted_credits,
                    total_burned_credits,
                ],
            },
        }
    }
    pub(super) fn summary(self) -> WorldBalanceReadV1 {
        match self {
            Self::MainToken {
                account_id,
                liquid_balance,
                vested_balance,
                restricted_starter_claim_balance,
                restricted_fee_grant_balance,
            } => WorldBalanceReadV1::MainToken {
                identity_utf8_bytes: account_id.len() as u64,
                liquid_balance,
                vested_balance,
                restricted_starter_claim_balance,
                restricted_fee_grant_balance,
            },
            Self::NodeAsset {
                node_id,
                power_credit_balance,
                total_minted_credits,
                total_burned_credits,
            } => WorldBalanceReadV1::NodeAsset {
                identity_utf8_bytes: node_id.len() as u64,
                power_credit_balance,
                total_minted_credits,
                total_burned_credits,
            },
        }
    }
}

fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}
