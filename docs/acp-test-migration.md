# ACP 测试迁移跟踪

原有 CLI 测试函数保留，按行为验证逐项迁移。原生协议及 Provider 私有配置断言根据 ACP 产品设计重写，业务权限与流程断言继续保留。状态依据实际测试结果更新。

| 原测试 / 新测试 | 阶段 | 保留或替换的行为 | 状态 |
| --- | --- | --- | --- |
| `native_workspace_defaults_to_type_directory_and_projects_use_their_preferred_directory` → `acp_workspace_defaults_and_project_preferred_directory` | Phase 3 | 工作目录默认值、Project preferred directory、目录隔离 | 通过（Rust 1.89.0） |
| `native_chat_forks_resume_at_the_anchor_for_both_providers` → `acp_chat_fork_survives_restart_and_deletes_independently` | Phase 4 | Soft Fork 上下文锚点、独立会话 | 通过（Rust 1.89.0） |
| `project_and_agent_instructions_are_frozen_for_native_session_resume` → `project_and_agent_instructions_are_frozen_for_acp_session_rebuild` | Phase 4 | Session 指令快照与恢复 | 通过（Rust 1.89.0） |
| `a_task_waits_when_its_extra_directory_overlaps_an_active_workspace` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `native_agents_import_and_share_type_config_with_per_agent_model_and_effort` → `acp_agent_defaults_are_independent_of_provider_and_verified_on_execution` | Phase 3 | 通用能力、默认配置、会话模型与强度隔离 | 通过（Rust 1.89.0） |
| `agents_default_to_rein_skills_and_can_opt_into_native_compatibility` → `acp_agents_expose_only_bundled_rein_skills` | Phase 4 | Rein Skills 和 Context Builder | 通过（Rust 1.89.0） |
| `native_skill_install_requires_consent_preserves_files_and_reports_shared_skills` → `bundled_skill_refresh_preserves_customized_manifest_and_uses_consent` | Phase 4 | Rein Skills 管理和保护用户文件，第三方安装功能删除 | 通过（Rust 1.89.0） |
| `skill_install_refuses_existing_incomplete_or_symlinked_skill_directories` → `bundled_skills_refuse_symlinked_directories_and_preserve_incomplete_files` | Phase 4 | Rein Skills 目录安全 | 通过（Rust 1.89.0） |
| `single_agent_can_plan_code_and_review_sequentially` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `spec_state_from_agent_controls_phases_without_matching_confirmation_words` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `spec_json_migration_preserves_files_and_rejects_invalid_state_without_dispatch` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `markdown_tasks_submit_idempotently_and_sync_without_agent_runs` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `spec_chat_revisions_rewind_and_require_a_choice_for_existing_next_documents` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `spec_edits_preserve_execution_standards_and_document_confirmation_versions` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `applying_a_spec_revision_preserves_runs_and_reconciles_pending_tasks` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `workflow_roles_sequence_handoffs_and_responsible_task_repair` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `workflow_unlinked_acceptance_failure_creates_one_repair_task` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `workflow_artifact_conflicts_and_requirement_chat_creation_are_safe` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `workflow_missing_handoff_manual_retry_pause_and_restart_do_not_skip_work` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `workflow_dispatch_artifact_error_returns_to_pending_instead_of_leaving_a_false_running_claim` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `workflow_stop_finds_execution_even_when_persisting_the_run_link_failed` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `local_cli_lifecycle_files_and_console_are_real` | Phase 2 | 注册、启停、权限、持久化与 Console 服务 | 通过（Rust 1.89.0） |
| `native_streams_resume_after_restart_and_idempotency` → `acp_streams_resume_after_restart_and_idempotency` | Phase 3/4 | ACP 流、恢复与 request_id 幂等 | 通过（Rust 1.89.0） |
| `acp_approvals_allow_concurrent_http_requests` | Phase 3 | ACP 动态审批与 HTTP 并发 | 通过（Rust 1.89.0） |
| `cancellation_shutdown_and_protocol_errors_clean_up_children` | Phase 3 | ACP 取消、超时及进程组回收 | 通过（Rust 1.89.0） |
| `projects_are_files_conflicting_edits_are_rejected_and_origins_are_checked` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `console_state_sse_sends_snapshots_changes_and_recovers_agent_file_errors` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `startup_recovers_stale_http_endpoint` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `retired_remote_agent_keeps_history_and_cannot_execute` → `acp_default_data_directory_preserves_existing_stable_data` | Phase 4 | 历史与新会话管理；旧远程数据仅保留在稳定分支和备份 | 通过（Rust 1.89.0） |
| `project_directories_default_to_first_validate_and_survive_restart` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `project_config_has_no_tasks_and_cannot_overwrite_sqlite_tasks` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `agent_settings_persist_validate_isolate_and_reach_native_launch` → `acp_agent_settings_persist_validate_and_protect_credentials` | Phase 3 | 通用启动配置与隔离、凭证安全 | 通过（Rust 1.89.0） |
| `spec_next_phase_status_requires_review_ready_documents_even_when_automatic_execution_is_paused` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `removed_project_knowledge_is_ignored_in_legacy_configs_and_runs` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `platform_commands_follow_the_turn_and_restrict_worker_access` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `resource_routes_scope_lists_and_preserve_cli_views` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `requirement_http_and_cli_share_atomic_project_edits` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `cli_project_requirement_spec_and_todo_share_console_state` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `platform_cli_document_revisions_and_plan_submission` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `platform_cli_chat_runs_and_diagnostics` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `platform_cli_bound_reports_and_verification` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `cli_output_modes_filter_count_and_continue_with_stable_keys` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `cli_output_pages_group_history_across_new_messages` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `cli_output_counts_sessions_runs_skills_and_agents` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `cli_memory_pages_omit_bodies_and_count_beyond_default_limit` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `http_credentials_are_run_scoped_and_never_downgrade` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `followup_commands_use_resource_apis_and_wait_contract` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `cli_delete_failure_preserves_project_and_requirement` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `cli_json_lifecycle_and_parse_errors_are_structured` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `agent_coordination_defers_spec_and_delivers_delegation_result` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `delegation_blockers_and_cancellation_are_persistent` | Phase 5 | 保留现有业务、权限与数据一致性断言 | 通过（Rust 1.89.0） |
| `acp_agent_registration_runs_streams_and_persists_configuration` | Phase 2 | 新 ACP 通用注册/流式/配置快照端到端 | 通过（Rust 1.89.0） |

## Phase 8 新增验证范围

`tests/acp_client.rs` 覆盖 v1/v2 协商、SDK 传输重建、前后台状态、回放和 Steer。`tests/cli.rs` 覆盖 Review 业务授权与目录锁、容量队列和 Probe、无 Git 接力、Inbox 结算、动态配置及额度用量。Console `inbox-v2.spec.ts`、`quota-usage.spec.ts` 和现有配置/任务测试验证相同业务接口。独立 ACP 实验测试由 CI 执行。实测结果及真实 Agent 矩阵见 [Roadmap](acp-roadmap.md)。
