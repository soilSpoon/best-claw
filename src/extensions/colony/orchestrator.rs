use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use crate::core::orchestration::{
    Orchestrator, OrchestratorError, SessionRequest, SessionResult, SessionRunner, UserRequest,
};

use super::state::{ColonyRunState, ColonyRunStatus, ColonyStep, ColonyStepType, ColonyWorkflow};

#[derive(Debug)]
pub struct ColonyOrchestrator {
    workflow: ColonyWorkflow,
    states: Mutex<HashMap<String, ColonyRunState>>,
}

impl ColonyOrchestrator {
    pub fn new(workflow: ColonyWorkflow) -> Self {
        Self {
            workflow,
            states: Mutex::new(HashMap::new()),
        }
    }

    pub fn workflow_id(&self) -> &str {
        &self.workflow.id
    }

    fn lock_states(&self) -> Result<MutexGuard<'_, HashMap<String, ColonyRunState>>, OrchestratorError> {
        self.states.lock().map_err(|_| OrchestratorError {
            message: "colony state lock poisoned".to_string(),
        })
    }

    fn render_prompt(template: &str, task: &str, last_output: Option<&str>) -> String {
        template
            .replace("{{task}}", task)
            .replace("{{last_output}}", last_output.unwrap_or(""))
    }

    fn find_step_index_by_id(&self, step_id: &str) -> Option<usize> {
        self.workflow
            .steps
            .iter()
            .position(|step| step.id == step_id)
    }

    fn move_to_next_after_success(&self, state: &mut ColonyRunState, step: &ColonyStep) -> Result<(), OrchestratorError> {
        match step.step_type {
            ColonyStepType::Work => {
                if step.verify_each {
                    let Some(verify_step_id) = step.verify_step_id.as_deref() else {
                        state.status = ColonyRunStatus::Failed;
                        return Err(OrchestratorError {
                            message: format!("step {} verify_each enabled without verify_step_id", step.id),
                        });
                    };
                    let Some(verify_index) = self.find_step_index_by_id(verify_step_id) else {
                        state.status = ColonyRunStatus::Failed;
                        return Err(OrchestratorError {
                            message: format!("step {} verify step {} not found", step.id, verify_step_id),
                        });
                    };
                    let mut resume_index = state.step_index + 1;
                    if resume_index == verify_index {
                        resume_index += 1;
                    }
                    state.resume_step_index = Some(resume_index);
                    state.step_index = verify_index;
                    state.status = ColonyRunStatus::Running;
                } else {
                    state.step_index += 1;
                    if state.step_index >= self.workflow.steps.len() {
                        state.status = ColonyRunStatus::Completed;
                    } else {
                        state.status = ColonyRunStatus::Running;
                    }
                }
            }
            ColonyStepType::Verify => {
                if let Some(resume_index) = state.resume_step_index.take() {
                    state.step_index = resume_index;
                } else {
                    state.step_index += 1;
                }
                if state.step_index >= self.workflow.steps.len() {
                    state.status = ColonyRunStatus::Completed;
                } else {
                    state.status = ColonyRunStatus::Running;
                }
            }
            ColonyStepType::Escalate => {
                state.status = ColonyRunStatus::Completed;
                state.step_index = self.workflow.steps.len();
                state.resume_step_index = None;
            }
        }
        Ok(())
    }

    fn handle_step_failure(
        &self,
        state: &mut ColonyRunState,
        step: &ColonyStep,
        detail: &str,
        reason: &str,
    ) -> Result<SessionResult, OrchestratorError> {
        let retry_limit = step.max_retries.max(1);
        let next_retry = state.retries_in_step.saturating_add(1);
        if next_retry < retry_limit {
            state.retries_in_step = next_retry;
            state.status = ColonyRunStatus::Running;
            return Err(OrchestratorError {
                message: format!(
                    "step {} {}, retry {}/{}: {}",
                    step.id,
                    reason,
                    next_retry,
                    retry_limit - 1,
                    detail
                ),
            });
        }

        if let Some(escalate_id) = step.escalate_to.as_deref()
            && let Some(escalate_index) = self.find_step_index_by_id(escalate_id)
        {
            state.step_index = escalate_index;
            state.retries_in_step = 0;
            state.resume_step_index = None;
            state.status = ColonyRunStatus::Running;
            return Err(OrchestratorError {
                message: format!(
                    "step {} {} and escalated to {}: {}",
                    step.id, reason, escalate_id, detail
                ),
            });
        }

        state.status = ColonyRunStatus::Failed;
        Err(OrchestratorError {
            message: format!(
                "step {} {} and retries exhausted: {}",
                step.id, reason, detail
            ),
        })
    }
}

impl Orchestrator for ColonyOrchestrator {
    fn handle(
        &self,
        req: UserRequest,
        runner: &dyn SessionRunner,
    ) -> Result<SessionResult, OrchestratorError> {
        if self.workflow.steps.is_empty() {
            return Err(OrchestratorError {
                message: "colony workflow has no steps".to_string(),
            });
        }

        let session_key = req.input.clone();

        let (step, prompt) = {
            let mut states = self.lock_states()?;
            let state = states
                .entry(session_key.clone())
                .or_insert_with(|| ColonyRunState::new(self.workflow.id.clone()));

            if matches!(state.status, ColonyRunStatus::Completed | ColonyRunStatus::Failed) {
                *state = ColonyRunState::new(self.workflow.id.clone());
            }

            state.status = ColonyRunStatus::Running;

            let Some(step) = self.workflow.steps.get(state.step_index).cloned() else {
                state.status = ColonyRunStatus::Completed;
                return Ok(SessionResult {
                    output: state.last_output.clone().unwrap_or_default(),
                });
            };

            let prompt = Self::render_prompt(&step.prompt_template, &req.input, state.last_output.as_deref());
            (step, prompt)
        };

        let result = runner.run_session(SessionRequest { input: prompt });

        let mut states = self.lock_states()?;
        let Some(state) = states.get_mut(&session_key) else {
            return Err(OrchestratorError {
                message: "colony session state missing".to_string(),
            });
        };

        match result {
            Ok(output) => {
                let expect_ok = step
                    .expects
                    .as_ref()
                    .map(|needle| output.output.contains(needle))
                    .unwrap_or(true);

                if expect_ok {
                    state.last_output = Some(output.output.clone());
                    state.retries_in_step = 0;
                    self.move_to_next_after_success(state, &step)?;
                    Ok(output)
                } else {
                    self.handle_step_failure(
                        state,
                        &step,
                        &output.output,
                        "expectation mismatch",
                    )
                }
            }
            Err(err) => self.handle_step_failure(state, &step, &err.message, "runner error"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use crate::core::orchestration::{SessionError, SessionRunner};

    use super::*;
    use crate::extensions::colony::state::{ColonyStep, ColonyWorkflow};

    #[derive(Debug)]
    struct QueueRunner {
        outputs: Mutex<VecDeque<Result<SessionResult, SessionError>>>,
        seen_inputs: Mutex<Vec<String>>,
    }

    impl QueueRunner {
        fn from_results(results: Vec<Result<SessionResult, SessionError>>) -> Self {
            Self {
                outputs: Mutex::new(VecDeque::from(results)),
                seen_inputs: Mutex::new(Vec::new()),
            }
        }

        fn seen_inputs(&self) -> Vec<String> {
            self.seen_inputs.lock().expect("seen inputs lock").clone()
        }
    }

    impl SessionRunner for QueueRunner {
        fn run_session(&self, req: SessionRequest) -> Result<SessionResult, SessionError> {
            self.seen_inputs
                .lock()
                .expect("seen inputs lock")
                .push(req.input);
            self.outputs
                .lock()
                .expect("outputs lock")
                .pop_front()
                .expect("queued output")
        }
    }

    fn request(input: &str) -> UserRequest {
        UserRequest {
            input: input.to_string(),
        }
    }

    #[test]
    fn completes_two_step_workflow_and_passes_last_output_template() {
        let workflow = ColonyWorkflow::new(
            "colony-basic",
            vec![
                ColonyStep::new("plan", "plan {{task}}"),
                ColonyStep::new("verify", "verify {{last_output}}"),
            ],
        );
        let orchestrator = ColonyOrchestrator::new(workflow);
        let runner = QueueRunner::from_results(vec![
            Ok(SessionResult {
                output: "PLAN_OK".to_string(),
            }),
            Ok(SessionResult {
                output: "VERIFY_OK".to_string(),
            }),
        ]);

        let first = orchestrator
            .handle(request("build feature"), &runner)
            .expect("first step success");
        let second = orchestrator
            .handle(request("build feature"), &runner)
            .expect("second step success");

        assert_eq!(first.output, "PLAN_OK");
        assert_eq!(second.output, "VERIFY_OK");
        assert_eq!(
            runner.seen_inputs(),
            vec!["plan build feature", "verify PLAN_OK"]
        );
    }

    #[test]
    fn retries_on_expectation_mismatch_then_succeeds() {
        let workflow = ColonyWorkflow::new(
            "colony-basic",
            vec![ColonyStep::new("verify", "{{task}}")
                .with_expects("STATUS: done")
                .with_max_retries(3)],
        );
        let orchestrator = ColonyOrchestrator::new(workflow);
        let runner = QueueRunner::from_results(vec![
            Ok(SessionResult {
                output: "STATUS: retry".to_string(),
            }),
            Ok(SessionResult {
                output: "STATUS: done".to_string(),
            }),
        ]);

        let first = orchestrator.handle(request("task"), &runner);
        assert!(first.is_err());
        assert!(
            first
                .expect_err("first should fail")
                .message
                .contains("expectation mismatch")
        );

        let second = orchestrator
            .handle(request("task"), &runner)
            .expect("second should pass");
        assert_eq!(second.output, "STATUS: done");
    }

    #[test]
    fn fails_when_runner_errors_exhaust_retries() {
        let workflow = ColonyWorkflow::new(
            "colony-basic",
            vec![ColonyStep::new("implement", "{{task}}")
                .with_expects("ok")
                .with_max_retries(2)],
        );
        let orchestrator = ColonyOrchestrator::new(workflow);
        let runner = QueueRunner::from_results(vec![
            Err(SessionError {
                message: "temporary failure".to_string(),
            }),
            Err(SessionError {
                message: "still failing".to_string(),
            }),
        ]);

        let first = orchestrator.handle(request("task"), &runner);
        assert!(first.is_err());
        assert!(
            first
                .expect_err("first retry")
                .message
                .contains("runner error, retry")
        );

        let second = orchestrator.handle(request("task"), &runner);
        assert!(second.is_err());
        assert!(
            second
                .expect_err("exhausted")
                .message
                .contains("retries exhausted")
        );
    }

    #[test]
    fn verify_each_routes_through_verify_step_and_resumes() {
        let workflow = ColonyWorkflow::new(
            "colony-v3",
            vec![
                ColonyStep::new("implement", "implement {{task}}")
                    .with_verify_each("verify"),
                ColonyStep::new("verify", "verify {{last_output}}")
                    .as_verify()
                    .with_expects("VERIFIED"),
                ColonyStep::new("finalize", "final {{last_output}}"),
            ],
        );

        let orchestrator = ColonyOrchestrator::new(workflow);
        let runner = QueueRunner::from_results(vec![
            Ok(SessionResult {
                output: "CHANGESET".to_string(),
            }),
            Ok(SessionResult {
                output: "VERIFIED".to_string(),
            }),
            Ok(SessionResult {
                output: "DONE".to_string(),
            }),
        ]);

        let _ = orchestrator
            .handle(request("task-1"), &runner)
            .expect("work step");
        let _ = orchestrator
            .handle(request("task-1"), &runner)
            .expect("verify step");
        let final_out = orchestrator
            .handle(request("task-1"), &runner)
            .expect("resume after verify");

        assert_eq!(final_out.output, "DONE");
        assert_eq!(
            runner.seen_inputs(),
            vec![
                "implement task-1".to_string(),
                "verify CHANGESET".to_string(),
                "final VERIFIED".to_string(),
            ]
        );
    }

    #[test]
    fn verify_failure_exhaustion_escalates_to_escalate_step() {
        let workflow = ColonyWorkflow::new(
            "colony-v3",
            vec![
                ColonyStep::new("implement", "implement {{task}}")
                    .with_verify_each("verify"),
                ColonyStep::new("verify", "verify {{last_output}}")
                    .as_verify()
                    .with_expects("STATUS: done")
                    .with_max_retries(1)
                    .with_escalate_to("escalate"),
                ColonyStep::new("escalate", "escalate {{last_output}}")
                    .as_escalate(),
            ],
        );

        let orchestrator = ColonyOrchestrator::new(workflow);
        let runner = QueueRunner::from_results(vec![
            Ok(SessionResult {
                output: "IMPLEMENTED".to_string(),
            }),
            Ok(SessionResult {
                output: "STATUS: retry".to_string(),
            }),
            Ok(SessionResult {
                output: "ESCALATED".to_string(),
            }),
        ]);

        let _ = orchestrator
            .handle(request("task-2"), &runner)
            .expect("implement success");

        let verify_result = orchestrator.handle(request("task-2"), &runner);
        assert!(verify_result.is_err());
        assert!(
            verify_result
                .expect_err("verify should escalate")
                .message
                .contains("escalated to escalate")
        );

        let escalate_result = orchestrator
            .handle(request("task-2"), &runner)
            .expect("escalate step runs");
        assert_eq!(escalate_result.output, "ESCALATED");

        assert_eq!(
            runner.seen_inputs(),
            vec![
                "implement task-2".to_string(),
                "verify IMPLEMENTED".to_string(),
                "escalate IMPLEMENTED".to_string(),
            ]
        );
    }
}
