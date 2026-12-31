# From Provider Adapter Harness to PandaCode Superharness

> **Status:** Architecture proposal / research in progress  
> **Scope:** A unified runtime architecture for PandaCode's 19 agent CLIs and future provider integrations.  
> **Origin:** Builds on the Provider Adapter Harness proposal in [#395](https://github.com/aicodeking/pandacode/issues/395), within the architecture epic [#393](https://github.com/aicodeking/pandacode/issues/393).

## Why this proposal exists

PandaCode currently supports a broad set of agent CLIs, but provider-specific behavior is distributed across protocol state machines, launch paths, parsers, capability checks, persistence, and UI-facing event handling. That makes new integrations expensive and makes important runtime behavior inconsistent across providers.

The Provider Adapter Harness proposal in #395 describes a common contract for this layer. This document develops that proposal into a broader **PandaCode Superharness** architecture: one runtime contract, a registry-driven adapter system, shared lifecycle and recovery semantics, and explicit integration points for memory, context folding, relay, and higher-level task reasoning.

This is a continuation and refinement of the proposal in #395, not a claim that the complete architecture is already implemented.

## Design goals

1. Give every supported agent CLI a single, explicit runtime contract.
2. Keep provider-specific protocol translation inside adapters rather than spreading provider checks through the core.
3. Preserve native session and reasoning continuity where a provider exposes it, without parsing or fabricating opaque provider state.
4. Normalize events, errors, capabilities, permissions, steering, usage, compaction, and lifecycle.
5. Make recovery and cross-provider handoff explicit, bounded, inspectable, and fail-open.
6. Allow the provider catalog to describe built-in and user-defined providers without conflating metadata with runtime behavior.
7. Keep Memory Fabric, OriginFold, Context Relay, and Loop Reasoning independently testable behind stable interfaces.
8. Make adding provider number 20 primarily an adapter/descriptor/fixture task rather than a broad core refactor.

## Proposed architecture

```text
PandaCode Superharness
├── Runtime Core
│   ├── process / transport lifecycle
│   ├── turn ordering and cancellation
│   ├── permissions, steering and retries
│   ├── normalized event stream
│   └── teardown and error policy
├── Provider Adapter Contract
│   ├── descriptor + status + capabilities
│   ├── session open / resume / restore / close
│   ├── input, output and event translation
│   └── continuity + compaction interfaces
├── Adapter Registry
│   ├── ACP family
│   ├── Claude stream family
│   ├── Codex app-server family
│   ├── native CLI adapters
│   └── direct HTTP / custom adapters
├── Provider Catalog
│   └── built-in and user-defined descriptors
└── Shared task/context services
    ├── Memory Fabric
    ├── OriginFold
    ├── Context Relay + task lifecycle
    └── Loop Reasoning
```

The Superharness owns runtime behavior. The Provider Catalog owns provider metadata and configuration. Shared task/context services consume explicit interfaces; they do not become hidden responsibilities of individual adapters.

## 1. Runtime contract

The initial contract should formalize the concepts already proposed in #395:

- **Descriptor:** stable id, display label, adapter family, transport, model metadata, and declared capabilities.
- **Status:** installation/path/version/auth/configuration state, gathered without silently starting a user task.
- **Capabilities:** tools, images, resume, reasoning continuity, compaction, steering, permissions, and other supported operations.
- **Session lifecycle:** open, initialize, send input, receive frames, suspend, resume/restore, cancel, and close.
- **Normalized events:** ordered message, reasoning, tool, permission, input, usage, compaction, lifecycle, and error events.
- **Continuity:** an explicit description of what state can survive a restart or provider handoff.
- **Error contract:** typed errors with retryability and retry hints; user cancellation and permission denial must not be mistaken for transient failures.

The existing `Step`-style transport result can remain the compatibility boundary while the internal contract is extracted incrementally. The frontend wire format should remain stable until a separately reviewed migration is justified.

## 2. Adapter families and registry

Prefer a small number of protocol-family adapters where behavior is genuinely shared, with provider-specific profiles for differences. Candidate families from #395 include:

| Family | Candidate coverage | Responsibility |
|---|---|---|
| ACP | OpenCode, Kimi, DeepSeek, Grok, Cline, Kilo, Copilot, Devin, Hermes, CommandCode, Antigravity | JSON-RPC lifecycle, session updates, permissions, modes |
| Claude stream | Claude and compatible stream-json integrations | stream parsing, hooks, approvals |
| Codex app-server | Codex | app-server protocol, threads, goals |
| Native | Pi, OMP, Muse, ZCode and other native protocols | native state machines and event translation |
| HTTP | user-defined OpenAI-, Anthropic-, and Gemini-compatible endpoints | request/response framing and provider-native state |

These are candidate groupings, not a frozen support matrix. Each adapter must be validated against recorded fixtures and actual protocol behavior before being moved into a family.

A registry should resolve a provider id to an adapter factory. Unknown ids should produce a typed error. Provider-specific string matches should progressively leave the runtime core and move into descriptors or adapter profiles.

## 3. Continuity and reasoning-state preservation

Continuity must be capability-driven and honest:

- **Native session continuity:** preserve the provider's session/thread identifier and use its documented resume/load mechanism.
- **Opaque reasoning replay:** where a direct API exposes provider-native reasoning payloads that must be replayed, store and replay them as opaque data. Do not parse, summarize, expose, or log private reasoning payloads.
- **No continuity:** explicitly report that a provider cannot resume or restore state; do not pretend a fresh session is a resumed one.

Persistence must be local, bounded, scoped to the session, and removed when the owning session is deleted. Missing or rejected continuity state should fall back to a safe fresh session and, where enabled, a Context Relay packet.

## 4. Compaction and context-window management

Compaction should be a first-class capability and event, not an assumption shared by every provider.

- Use native compaction only when the provider advertises and supports it.
- Otherwise, use a documented fallback such as OriginFold or a bounded harness summary.
- Keep compaction state inspectable and reversible where the underlying design permits.
- Never silently discard source history.
- Preserve prompt-cache prefix invariants where OriginFold is used.
- If a provider does not support compaction, report that limitation instead of advertising a capability it cannot fulfill.

## 5. Context Relay integration and the remaining work in #453

The current Context Relay implementation proposal in [#453](https://github.com/aicodeking/pandacode/pull/453) is a valuable first slice. Its description explicitly records that some work is deferred because #394, #395, and #396 are not yet integrated.

The Superharness should provide the runtime primitives needed to complete those deferred capabilities. In particular, the following remain follow-up work and must not be represented as already delivered by #453:

| Deferred capability noted in #453 | Superharness contribution needed |
|---|---|
| Automatically launch the next agent | Target adapter resolution, session creation, safe dispatch and lifecycle orchestration |
| Carry reasoning state | Continuity contract and provider-specific resume/replay support |
| Native compaction | Capability discovery, normalized compaction events and adapter implementation |
| Cross-provider relay | Compatibility checks and target-specific packet adaptation |
| OriginFold integration | A stable fold-block reference/restore interface |
| Memory Fabric integration | Scoped memory lookup and bounded context composition |
| Ask-done-after-each-turn behavior | Shared task lifecycle and completion policy |
| Stall detection / watchdog | Runtime activity signals and explicit timeout policy |
| Benchmark mode | A reproducible policy preset over retry, relay, checkpoint and done-gate settings |

The existing relay packet and task lifecycle should remain independently useful. Superharness integration should enhance it through explicit interfaces rather than making relay depend on undocumented adapter internals.

## 6. Memory Fabric integration

[Memory Fabric #394](https://github.com/aicodeking/pandacode/issues/394) supplies durable, scoped project/thread/user facts. Its contract should remain local, opt-in, bounded, and fail-open.

The Superharness should consume Memory Fabric through a narrow context-provider interface. It should not own the memory database, silently enable memory, or turn remembered reference material into instructions.

The original Memory Fabric implementation was proposed in #405 and subsequently ported against current main in [#506](https://github.com/aicodeking/pandacode/pull/506). The #506 description explicitly credits @samgsx for the feature, storage design, and default-off/bounded/fail-open rules. That attribution and the agreed hand-off should remain intact.

## 7. Provider Catalog integration

[Provider Catalog #398](https://github.com/aicodeking/pandacode/issues/398) describes descriptors and user-defined provider configuration. Keep the boundary clear:

- Catalog: identity, transport configuration, model metadata, user configuration, and declared capabilities.
- Superharness: runtime lifecycle, event translation, continuity, permissions, and execution behavior.

The catalog may supply adapter descriptors, but it must not become a second runtime implementation.

## 8. OriginFold integration

[OriginFold #396](https://github.com/aicodeking/pandacode/issues/396) owns reversible conversation folding and cache-prefix preservation.

Superharness should call OriginFold through a bounded interface and treat fold blocks as references to recoverable source history. Folding must remain fail-open and must not silently delete the live turn or source records.

## 9. Loop Reasoning integration

[Loop Reasoning #404](https://github.com/aicodeking/pandacode/issues/404) is a higher-level orchestration architecture. It should use Superharness as a provider-independent execution substrate while retaining its own canonical task state, validation, budgets, and verification rules.

Loop Reasoning must not be merged into the adapter contract itself. The model proposes; the controller validates; the runtime executes; independent verification determines whether acceptance criteria are met.

## 10. Research and validation plan

The Superharness is research-led and should be finalized against protocol evidence, not just a broad interface diagram.

Before freezing the contract:

1. Inventory all 19 currently supported CLIs and map their launch, session, event, permission, resume, compaction, and error behaviors.
2. Compare each candidate adapter family against official protocol documentation and recorded real-world frames.
3. Identify which capabilities are native, emulated, unsupported, or unknown for each provider.
4. Build a capability matrix and mark evidence for every entry.
5. Prototype the contract against one ACP provider, one stream-based provider, one app-server provider, and one native provider.
6. Replay recorded fixtures to prove event ordering and compatibility.
7. Test crash recovery, cancellation, resume failure, duplicate delivery, and fail-open behavior.
8. Measure the cost of adding a new provider before and after the registry extraction.
9. Review privacy boundaries: no telemetry, no secret leakage, and no hidden reasoning exposure.
10. Publish the final architecture and phased implementation plan before broad migration.

Research references and benchmark claims already listed in #395 should be re-checked against their primary sources before being used as acceptance evidence. Any performance claim must identify the exact harness, model, configuration, and benchmark conditions.

## 11. Suggested implementation phases

### Phase A — Contract and inventory
Freeze the capability vocabulary, lifecycle states, event schema, error model, and adapter inventory. No provider migration yet.

### Phase B — Runtime seam
Extract the shared lifecycle and event normalization behind a compatibility layer. Keep existing providers working.

### Phase C — Pilot adapters
Move a small representative set of providers and prove fixture parity before migrating the rest.

### Phase D — Registry and catalog
Replace provider-specific core match arms incrementally. Add user-defined descriptors only after the generic adapter path is proven.

### Phase E — Continuity and compaction
Implement native resume, opaque continuity where supported, and capability-driven compaction.

### Phase F — Shared context and task lifecycle
Complete Context Relay integration with Memory Fabric and OriginFold, including automatic target launch, cross-provider adaptation, watchdog policy, and benchmark mode.

### Phase G — Loop Reasoning integration
Expose the stable execution interface to the higher-level reasoning controller without coupling its canonical state to provider internals.

## 12. Ownership, attribution, and collaboration

This proposal is a continuation of the Provider Adapter Harness architecture proposed by @samgsx in #395 and the connected design work tracked under #393.

The Superharness architecture is still under research and is intended to be led and finalized by @samgsx, who can provide the broader research context and connect the runtime, provider, continuity, and task-lifecycle pieces.

Contributions, implementation work, review, corrections, and improvements from other contributors are welcome. Credit is flexible: contributors may receive implementation or co-design credit where appropriate, and @samgsx is not asking anyone to avoid useful work. Where practical, please retain attribution to the original proposal and architecture; if a contributor prefers to take broader credit for a substantial redesign or implementation, that can be discussed openly.

The related implementation work in #453 and #506 is valuable and should continue. The intent is to coordinate the remaining interfaces and missing capabilities so that the work converges on one coherent Superharness rather than leaving parallel, partially overlapping runtime layers.

The broader #393 epic and final Superharness architecture are being kept with @samgsx to coordinate the research, integration order, and finalization. Contributors can help complete individual slices and review the design without needing to take over the epic.

## Non-goals

- Claiming that all 19 CLIs already conform to the proposed contract.
- Replacing provider-specific protocol behavior with lossy lowest-common-denominator abstractions.
- Exposing or persisting private chain-of-thought.
- Enabling memory, telemetry, cloud sync, or background provider requests by default.
- Treating a checkpoint, relay, or model-generated completion claim as independently verified success.
- Rewriting all providers in one risky migration.

## Relationship to the existing work

- Epic and architecture coordination: [#393](https://github.com/aicodeking/pandacode/issues/393)
- Provider Adapter Harness foundation: [#395](https://github.com/aicodeking/pandacode/issues/395)
- Provider Catalog: [#398](https://github.com/aicodeking/pandacode/issues/398)
- Memory Fabric: [#394](https://github.com/aicodeking/pandacode/issues/394), [#405](https://github.com/aicodeking/pandacode/pull/405), [#506](https://github.com/aicodeking/pandacode/pull/506)
- OriginFold: [#396](https://github.com/aicodeking/pandacode/issues/396)
- Context Relay: [#397](https://github.com/aicodeking/pandacode/issues/397), [#453](https://github.com/aicodeking/pandacode/pull/453)
- Loop Reasoning: [#404](https://github.com/aicodeking/pandacode/issues/404)
- ACP model-authentication symptom and interim fix: [#391](https://github.com/aicodeking/pandacode/issues/391), [#392](https://github.com/aicodeking/pandacode/pull/392)
