-- Phase 2 Entities: LLM/Chat Platform (AI Native Agent)
-- PRD §3.7, §5.2.16–5.2.22, §14.4 D20/D21/D22/D23

-- LLM Provider registry
-- PRD §5.2.16, §14.4 D21
CREATE TABLE IF NOT EXISTS llm_providers (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL,
    provider_type TEXT NOT NULL CHECK (provider_type IN ('openai_compatible', 'anthropic', 'azure_openai', 'bedrock', 'vllm', 'ollama')),
    base_url TEXT NOT NULL,
    credential_ref TEXT NOT NULL,
    capability_flags JSONB NOT NULL DEFAULT '{}',
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID
);

CREATE INDEX IF NOT EXISTS llm_providers_type_idx ON llm_providers (provider_type);
CREATE INDEX IF NOT EXISTS llm_providers_active_idx ON llm_providers (is_active) WHERE is_active;

-- LLM Model registry
-- PRD §5.2.17, §14.4 D21
CREATE TABLE IF NOT EXISTS llm_models (
    id UUID PRIMARY KEY,
    provider_id UUID NOT NULL REFERENCES llm_providers (id) ON DELETE CASCADE,
    model_name TEXT NOT NULL,
    context_window INTEGER NOT NULL DEFAULT 4096 CHECK (context_window > 0),
    supports_tool_calling BOOLEAN NOT NULL DEFAULT false,
    supports_streaming BOOLEAN NOT NULL DEFAULT false,
    validation_status TEXT NOT NULL DEFAULT 'unknown' CHECK (validation_status IN ('unknown', 'valid', 'invalid', 'degraded')),
    last_validated_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS llm_models_provider_idx ON llm_models (provider_id);
CREATE INDEX IF NOT EXISTS llm_models_validation_idx ON llm_models (validation_status);

-- Model Routing configuration (per use-case)
-- PRD §5.2.18, §14.4 D21
CREATE TABLE IF NOT EXISTS model_routing (
    id UUID PRIMARY KEY,
    use_case TEXT NOT NULL CHECK (use_case IN ('chat_agent', 'explanations', 'draft_generation', 'forecast_narrative')),
    provider_id UUID NOT NULL REFERENCES llm_providers (id),
    model_id UUID NOT NULL REFERENCES llm_models (id),
    parameters JSONB NOT NULL DEFAULT '{}',
    fallback_chain JSONB NOT NULL DEFAULT '[]',
    effective_from TIMESTAMPTZ NOT NULL DEFAULT now(),
    effective_to TIMESTAMPTZ,
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS model_routing_use_case_idx ON model_routing (use_case);
CREATE INDEX IF NOT EXISTS model_routing_active_idx ON model_routing (is_active) WHERE is_active;

-- Golden-prompt Validation Runs
-- PRD §5.2.19, §14.4 D21
CREATE TABLE IF NOT EXISTS validation_runs (
    id UUID PRIMARY KEY,
    model_id UUID NOT NULL REFERENCES llm_models (id) ON DELETE CASCADE,
    suite_version TEXT NOT NULL,
    per_prompt_results JSONB NOT NULL DEFAULT '[]',
    overall_pass BOOLEAN NOT NULL,
    total_prompts INTEGER NOT NULL DEFAULT 0,
    passed_prompts INTEGER NOT NULL DEFAULT 0,
    failed_prompts INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS validation_runs_model_idx ON validation_runs (model_id);
CREATE INDEX IF NOT EXISTS validation_runs_created_idx ON validation_runs (created_at);

-- Chat Sessions
-- PRD §5.2.20, §14.4 D22
CREATE TABLE IF NOT EXISTS chat_sessions (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL,
    title TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_message_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS chat_sessions_user_idx ON chat_sessions (user_id);
CREATE INDEX IF NOT EXISTS chat_sessions_last_msg_idx ON chat_sessions (last_message_at DESC);

-- Chat Messages
-- PRD §5.2.21, §14.4 D22
CREATE TABLE IF NOT EXISTS chat_messages (
    id UUID PRIMARY KEY,
    session_id UUID NOT NULL REFERENCES chat_sessions (id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'system', 'tool')),
    content TEXT,
    tool_calls JSONB,
    token_input INTEGER DEFAULT 0,
    token_output INTEGER DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS chat_messages_session_idx ON chat_messages (session_id, created_at);

-- Tool Call Audit Log
-- PRD §5.2.22, §3.7.2, §14.4 D20/D22
CREATE TABLE IF NOT EXISTS tool_call_logs (
    id UUID PRIMARY KEY,
    session_id UUID NOT NULL,
    message_id UUID,
    user_id UUID NOT NULL,
    tool_name TEXT NOT NULL,
    args_hash TEXT NOT NULL,
    args_json JSONB NOT NULL,
    result_summary TEXT,
    latency_ms INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('success', 'error', 'blocked', 'timeout')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS tool_call_logs_session_idx ON tool_call_logs (session_id);
CREATE INDEX IF NOT EXISTS tool_call_logs_user_idx ON tool_call_logs (user_id);
CREATE INDEX IF NOT EXISTS tool_call_logs_tool_idx ON tool_call_logs (tool_name);
CREATE INDEX IF NOT EXISTS tool_call_logs_created_idx ON tool_call_logs (created_at);

-- Updated triggers for Phase 2 tables
DROP TRIGGER IF EXISTS update_llm_providers_updated_at ON llm_providers;
CREATE TRIGGER update_llm_providers_updated_at BEFORE UPDATE ON llm_providers FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_llm_models_updated_at ON llm_models;
CREATE TRIGGER update_llm_models_updated_at BEFORE UPDATE ON llm_models FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_model_routing_updated_at ON model_routing;
CREATE TRIGGER update_model_routing_updated_at BEFORE UPDATE ON model_routing FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
