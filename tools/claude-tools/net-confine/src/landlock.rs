//! The Landlock rules: TCP ports, abstract unix sockets and signals.

use std::num::NonZeroU16;

use ::landlock::{
    AccessNet, CompatLevel, Compatible, NetPort, RestrictionStatus, Ruleset, RulesetAttr,
    RulesetCreatedAttr, RulesetError, RulesetStatus, Scope,
};
use clap::Args;

const REQUIREMENT: &str = "net-confine needs Linux 6.12 or newer with Landlock active";

/// The TCP ports that stay usable. Port 0 is not among them: a Landlock bind rule for it would
/// allow the whole ephemeral range.
#[derive(Args)]
pub struct TcpPorts {
    /// A TCP port to which connections stay possible, on any address.
    #[arg(long, value_name = "PORT")]
    pub connect: Vec<NonZeroU16>,
    /// A TCP port that stays bindable.
    #[arg(long, value_name = "PORT")]
    pub bind: Vec<NonZeroU16>,
}

impl TcpPorts {
    /// Sets no-new-privileges and then limits this thread, and what it executes, to these ports.
    pub fn restrict(&self) -> Result<(), String> {
        let status = self
            .enforce()
            .map_err(|e| format!("cannot apply the Landlock rules: {e}; {REQUIREMENT}"))?;

        if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
            return Err(format!(
                "the Landlock rules are not fully enforced; {REQUIREMENT}"
            ));
        }

        Ok(())
    }

    fn enforce(&self) -> Result<RestrictionStatus, RulesetError> {
        let mut ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessNet::ConnectTcp | AccessNet::BindTcp)?
            .scope(Scope::AbstractUnixSocket | Scope::Signal)?
            .create()?;

        for (ports, access) in [
            (&self.connect, AccessNet::ConnectTcp),
            (&self.bind, AccessNet::BindTcp),
        ] {
            for port in ports {
                ruleset = ruleset.add_rule(NetPort::new(port.get(), access))?;
            }
        }

        ruleset.restrict_self()
    }
}
