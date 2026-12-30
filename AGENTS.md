# Repository AI agent instructions

**Atto agent references** · [atto-root-prompt.md](https://gist.github.com/ORESoftware/5651b3aa82d77a4c41c7842771c267d0) · [atto-lang.md](https://gist.github.com/ORESoftware/cc7f76c0b74192c8101853693ad08cf5)


<!-- org-merge-review-policy:begin -->
> **Canonical Atto PR governance:** [atto-lang/.github/AGENTS.md](https://github.com/atto-lang/.github/blob/main/AGENTS.md) is authoritative; this local summary never overrides effective branch protection, security CODEOWNERS, or required material CI.
>
> **One persistent human approval per PR:** Exactly one independent GitHub `APPROVED` review from **either** `the1mills` (GitHub ID `2148448`) **OR** `ORESoftware` (GitHub ID `11139560`) fills the human slot. Never require both. No self-approval; verify reviewer ID and active review state. Ordinary commits, rebases and merges from `main` do **not** demand another human approval. Dismissals, revocations, blocking `CHANGES_REQUESTED` and GitHub protections remain effective.
>
> **Ready age 0–72h:** Same one human approval **plus** current-cycle, current-head, independently verified **OpenAI** and **Anthropic** attestations. **Ready age 72–240h:** Same one human approval; no additional AI slot, but perform and document the mandatory competing/overlapping-PR audit before merging. **Ready age ≥240h:** Reuse the human approval and require fresh post-240h current-head OpenAI **and** Anthropic attestations. The Ready clock starts at the latest genuine Draft→Ready event (or creation when opened Ready); a new Ready cycle resets AI freshness, not the valid human approval.
>
> **Drafts and holds:** At ≥72 consecutive hours in the current Draft cycle, promote only with genuine passing exact-head material CI, verified current labels and no hard hold. `keep-as-draft`, `keep-draft` and `not-ready` prevent automatic promotion **and** automated merging. Never game the draft clock. Reread labels, current head, checks and GitHub protections immediately before action. Fail closed if evidence is missing.
>
> **Security:** Approval policy text is not merge authorization or permission to export private source. Preserve all actual GitHub rules, CODEOWNERS restrictions, source-security checks and conflict/overlap review. If Actions cannot start, use only an authorized private SHA-verified Git-tree carrier, not cross-organization checkout tokens. Check the [legacy Oreslang migration map](https://github.com/ores-truffle-oreslang/.github/blob/main/governance/atto-migration-map.json) before duplicating features.
<!-- org-merge-review-policy:end -->

<!-- org-zero-step-ci-recovery:begin -->
> **MANDATORY ZERO-STEP CI RECOVERY (every PR and agent run):** Failed/cancelled Actions with zero actual steps, `steps=null`/`[]`, or no runner admission are **NOT_EXECUTED**, not compiler failures or passes. If the source org is out of Actions minutes, immediately look for a **different org with an authorized private carrier and available Actions capacity**; prove capacity using a source-free, stepful run. Private source **cannot** be checked out by the carrier's cross-org `GITHUB_TOKEN`: never provide PATs/tokens or secrets. **Only after authenticated independent authorization of exact source head/tree and destination owner/repo ID, readers, retention, and effective source export guard**, copy the Git tree through the GitHub connector to a temporary branch within that private carrier. Verify **every blob SHA, path, mode and complete root tree SHA** before stepful tests; carrier uses its **own local token and minutes**. **Explicit export DENIED/unapproved overrides this workflow: NO MIRROR, escalate.** Record source/carrier SHA, actual runner steps/results, and remaining `NOT_VERIFIED` coverage; never bypass reviews, protected main, or source policy. See [canonical mandatory zero-step runbook](https://github.com/atto-lang/.github/blob/main/governance/ci-zero-step-recovery.md).
<!-- org-zero-step-ci-recovery:end -->



## AI authorship and model provenance

Follow the [canonical AttoLang policy](https://github.com/atto-lang/.github/blob/main/AGENTS.md#ai-authorship-and-model-provenance) on every AI-created or AI-assisted change.

- End each AI-assisted commit message with a blank line and these Git trailers, one per line. Replace placeholders with runtime-reported values. Use `unknown` for unavailable fields. Never infer a model from an account, tool, writing style or requested alias.

```text
AI-Participation: <assisted|generated>
AI-Assisted: true
AI-Provider: <provider>
AI-Model: <exact-model-id>
AI-Agent: <agent-or-harness>
AI-Role: <contribution>
AI-Attribution: self-reported
```

- Use `generated` for agent-authored changes and `assisted` for human-authored changes with material AI help. Human-only work may declare `none` without model fields. Missing evidence means unknown. Prefer trusted launcher or provider records to self-identification.
- In every PR you open or update, maintain an **AI provenance** section listing each contributor's provider, model, agent, role and evidence level. Distinguish who opened the PR from who wrote, tested, reviewed or integrated the change. Include a JSON object between `<!-- ai-provenance:start -->` and `<!-- ai-provenance:end -->` with `schema_version: 1`, `participation` and an `agents` array of provider, model, agent, role and attribution records. Include subagents. Identify your model in AI reviews separately.
- Apply the corresponding lowercase PR labels `ai:<participation>`, `ai-provider:<provider>`, `model:<model>`, `agent:<agent>`, `ai-role:<role>` and `provenance:self-reported`. Use `authorship:multi-model` for multiple contributing models. Never use review or approval labels for authorship. Preserve other contributors' labels and all governance holds. If labels are unavailable or unauthorized, record the missing labels in the PR and report the gap.
- Preserve attribution through amendments, rebases, cherry-picks, conflict resolution and squash merges. Retain each contributor's role and add your own. Never claim verified identity without independent evidence. Keep human Git identities intact and omit secrets, private prompts and sensitive identifiers. Attribution never substitutes for tests or approvals.
