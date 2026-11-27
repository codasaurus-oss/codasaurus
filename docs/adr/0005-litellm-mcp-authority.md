# ADR 0005: LiteLLM, MCP and action authority

- Status: accepted
- Date: 2026-11-27

## Context

LiteLLM supports provider-normalized model parameters, model-dependent tool calling and an MCP gateway
with tool listing/calling and scoped access. These features can remove provider-specific plumbing, but
they do not understand Codasaurus tenant ownership, review policy, evidence validity or human approval.

## Decision

- LiteLLM is the only model/provider gateway and may own provider translation, routing, provider retry
  and MCP transport aggregation.
- Codasaurus owns offline enforcement, approved aliases, prompt/schema versions, context selection,
  time/token/cost limits, persisted provenance and validation.
- Codasaurus owns MCP connection ownership, OAuth grants, tool risk/capability allowlists, argument and
  response validation, audit and repository/profile scope.
- Models receive only explicitly allowed tools. Repository and tool content is labelled untrusted.
- Tool loops have step, time, token, cost and response-size bounds.
- Mutations are typed proposals. A human approval binds actor, capability, exact arguments and expiry;
  any argument change invalidates approval.
- Offline mode is enforced before client construction or network work and has a zero-connection test.
- LiteLLM capabilities are discovered for the exact model because tool/parameter support varies by
  provider and model.

## Consequences

Codasaurus delegates transport mechanics without delegating authorization. Native integrations remain
only where critical lifecycle behavior cannot be expressed reliably through MCP; the frontend still
shows one logical connection.

## References

- [LiteLLM input parameters](https://docs.litellm.ai/docs/completion/input)
- [LiteLLM MCP gateway](https://docs.litellm.ai/docs/mcp)
- [OWASP prompt injection guidance](https://genai.owasp.org/llm2026/llm012026-prompt-injection/)
