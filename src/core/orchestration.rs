#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRequest {
    pub input: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionResult {
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionError {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRequest {
    pub input: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrchestratorError {
    pub message: String,
}

pub trait SessionRunner: Send + Sync {
    fn run_session(&self, req: SessionRequest) -> Result<SessionResult, SessionError>;
}

pub trait Orchestrator: Send + Sync {
    fn handle(
        &self,
        req: UserRequest,
        runner: &dyn SessionRunner,
    ) -> Result<SessionResult, OrchestratorError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPolicyContext {
    pub input: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    Deny(String),
}

pub trait SessionPolicy: Send + Sync {
    fn evaluate(&self, ctx: &SessionPolicyContext) -> PolicyDecision;
}

#[cfg(test)]
mod tests {
    use super::{
        Orchestrator, OrchestratorError, PolicyDecision, SessionPolicy, SessionPolicyContext,
        SessionRequest, SessionResult, SessionRunner, UserRequest,
    };

    struct EchoRunner;

    impl SessionRunner for EchoRunner {
        fn run_session(&self, req: SessionRequest) -> Result<SessionResult, super::SessionError> {
            Ok(SessionResult { output: req.input })
        }
    }

    struct PassThroughOrchestrator;

    impl Orchestrator for PassThroughOrchestrator {
        fn handle(
            &self,
            req: UserRequest,
            runner: &dyn SessionRunner,
        ) -> Result<SessionResult, OrchestratorError> {
            runner
                .run_session(SessionRequest { input: req.input })
                .map_err(|err| OrchestratorError {
                    message: err.message,
                })
        }
    }

    struct DenyAllPolicy;

    impl SessionPolicy for DenyAllPolicy {
        fn evaluate(&self, _ctx: &SessionPolicyContext) -> PolicyDecision {
            PolicyDecision::Deny("blocked".to_string())
        }
    }

    #[test]
    fn orchestrator_can_delegate_to_runner() {
        let orchestrator = PassThroughOrchestrator;
        let output = orchestrator
            .handle(
                UserRequest {
                    input: "hello".to_string(),
                },
                &EchoRunner,
            )
            .expect("handle request");

        assert_eq!(output.output, "hello");
    }

    #[test]
    fn policy_decision_is_explicit() {
        let policy = DenyAllPolicy;
        let decision = policy.evaluate(&SessionPolicyContext {
            input: "hello".to_string(),
        });

        assert_eq!(decision, PolicyDecision::Deny("blocked".to_string()));
    }
}
