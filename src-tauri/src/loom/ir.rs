//! Causal keys are scoped to a world. An epoch change permits revision counters to restart.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorldId(pub String);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Epoch(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Revision(pub Epoch, pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delta {
    #[cfg(test)]
    Append(String),
    #[cfg(test)]
    Replace(String),
    Reduce(i64),
}

#[derive(Clone, Debug)]
pub struct Put {
    pub world: WorldId,
    pub key: String,
    pub revision: Revision,
    pub delta: Delta,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectClass {
    Pure,
    ClosedVfs,
    Open,
    Mutating,
}

#[cfg(test)]
impl EffectClass {
    pub fn speculative(self) -> bool {
        matches!(self, Self::Pure | Self::ClosedVfs)
    }
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Derive {
    pub world: WorldId,
    pub query: String,
    pub dependencies: Vec<String>,
    /// Includes the evaluator version, toolchain and configuration identity.
    pub evaluator: String,
    pub effect: EffectClass,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConsumerId {
    Ui(String),
    #[cfg(test)]
    Tile(String),
    #[cfg(test)]
    Remote(String),
    #[cfg(test)]
    Verifier(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interest {
    All,
    #[cfg(test)]
    Key(String),
}

impl Interest {
    pub fn matches(&self, _key: &str) -> bool {
        match self {
            Self::All => true,
            #[cfg(test)]
            Self::Key(k) => k == _key,
        }
    }
}

/// Monotonic ticks in the host scheduler's clock.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Deadline(pub u64);

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    Preview,
    Authoritative,
}

#[derive(Clone, Debug)]
pub struct Observe {
    pub world: WorldId,
    pub consumer: ConsumerId,
    pub interest: Interest,
    #[cfg(test)]
    pub deadline: Deadline,
    #[cfg(test)]
    pub authority: Authority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceKind {
    Approval,
    Write,
    Completion,
    Done,
    SideEffect,
    #[cfg(test)]
    Notification,
    #[cfg(test)]
    QueueDispatch,
    #[cfg(test)]
    PrDetect,
    #[cfg(test)]
    BotReply,
    #[cfg(test)]
    UnreadMark,
    #[cfg(test)]
    VisibilityFlip,
    #[cfg(test)]
    Promotion,
    Seal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fence {
    pub world: WorldId,
    pub frontier: Revision,
    pub required_observations: Vec<ConsumerId>,
    pub kind: FenceKind,
}
