#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColonyRunStatus {
    Idle,
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColonyStepType {
    Work,
    Verify,
    Escalate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonyStep {
    pub id: String,
    pub step_type: ColonyStepType,
    pub prompt_template: String,
    pub expects: Option<String>,
    pub max_retries: u8,
    pub verify_each: bool,
    pub verify_step_id: Option<String>,
    pub escalate_to: Option<String>,
}

impl ColonyStep {
    pub fn new(id: impl Into<String>, prompt_template: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            step_type: ColonyStepType::Work,
            prompt_template: prompt_template.into(),
            expects: None,
            max_retries: 1,
            verify_each: false,
            verify_step_id: None,
            escalate_to: None,
        }
    }

    pub fn as_verify(mut self) -> Self {
        self.step_type = ColonyStepType::Verify;
        self
    }

    pub fn as_escalate(mut self) -> Self {
        self.step_type = ColonyStepType::Escalate;
        self
    }

    pub fn with_expects(mut self, expects: impl Into<String>) -> Self {
        self.expects = Some(expects.into());
        self
    }

    pub fn with_max_retries(mut self, max_retries: u8) -> Self {
        self.max_retries = max_retries.max(1);
        self
    }

    pub fn with_verify_each(mut self, verify_step_id: impl Into<String>) -> Self {
        self.verify_each = true;
        self.verify_step_id = Some(verify_step_id.into());
        self
    }

    pub fn with_escalate_to(mut self, step_id: impl Into<String>) -> Self {
        self.escalate_to = Some(step_id.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonyWorkflow {
    pub id: String,
    pub steps: Vec<ColonyStep>,
}

impl ColonyWorkflow {
    pub fn new(id: impl Into<String>, steps: Vec<ColonyStep>) -> Self {
        Self {
            id: id.into(),
            steps,
        }
    }

    pub fn single_step(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            id,
            steps: vec![ColonyStep::new("step-1", "{{task}}")],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonyRunState {
    pub workflow_id: String,
    pub step_index: usize,
    pub retries_in_step: u8,
    pub last_output: Option<String>,
    pub resume_step_index: Option<usize>,
    pub status: ColonyRunStatus,
}

impl ColonyRunState {
    pub fn new(workflow_id: impl Into<String>) -> Self {
        Self {
            workflow_id: workflow_id.into(),
            step_index: 0,
            retries_in_step: 0,
            last_output: None,
            resume_step_index: None,
            status: ColonyRunStatus::Idle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ColonyRunState, ColonyRunStatus, ColonyStep, ColonyStepType, ColonyWorkflow,
    };

    #[test]
    fn colony_state_starts_idle() {
        let state = ColonyRunState::new("colony-basic");
        assert_eq!(state.workflow_id, "colony-basic");
        assert_eq!(state.step_index, 0);
        assert_eq!(state.retries_in_step, 0);
        assert_eq!(state.last_output, None);
        assert_eq!(state.resume_step_index, None);
        assert_eq!(state.status, ColonyRunStatus::Idle);
    }

    #[test]
    fn colony_step_builder_applies_expect_retry_verify_and_escalate() {
        let step = ColonyStep::new("work", "do {{task}}")
            .with_expects("STATUS: done")
            .with_max_retries(3)
            .with_verify_each("verify")
            .with_escalate_to("escalate");

        assert_eq!(step.step_type, ColonyStepType::Work);
        assert_eq!(step.expects, Some("STATUS: done".to_string()));
        assert_eq!(step.max_retries, 3);
        assert!(step.verify_each);
        assert_eq!(step.verify_step_id.as_deref(), Some("verify"));
        assert_eq!(step.escalate_to.as_deref(), Some("escalate"));
    }

    #[test]
    fn colony_step_types_can_be_switched() {
        let verify = ColonyStep::new("verify", "verify {{last_output}}").as_verify();
        let escalate = ColonyStep::new("escalate", "escalate {{last_output}}").as_escalate();

        assert_eq!(verify.step_type, ColonyStepType::Verify);
        assert_eq!(escalate.step_type, ColonyStepType::Escalate);
    }

    #[test]
    fn single_step_workflow_has_default_task_template() {
        let workflow = ColonyWorkflow::single_step("colony-basic");
        assert_eq!(workflow.id, "colony-basic");
        assert_eq!(workflow.steps.len(), 1);
        assert_eq!(workflow.steps[0].prompt_template, "{{task}}");
    }
}
