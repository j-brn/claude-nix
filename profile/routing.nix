# The routing table: per preset, the models and efforts of sessions, agents and background calls.
# Claude routes use full IDs, since the aliases move with Claude Code releases.
{
  anthropic = {
    main = { model = "claude-opus-5-6[1m]"; effort = "high"; };
    subagentDefault = { model = "claude-sonnet-5-6"; effort = "medium"; };
    background = "claude-haiku-5-5";
    observer = "claude-haiku-5-5";
    observerSmart = "claude-sonnet-5-6";
    agents = {
      advisor = { model = "claude-fable-5-2[1m]"; effort = "medium"; };
      architect = { model = "claude-fable-5-2[1m]"; effort = "medium"; };
      architect-fallback = { model = "claude-opus-5-6[1m]"; effort = "medium"; };
      challenger = { model = "claude-opus-5-6[1m]"; effort = "high"; };
      designer = { model = "claude-opus-5-6[1m]"; effort = "high"; };
      design-reviewer = { model = "claude-sonnet-5-6"; effort = "medium"; };
      drone = { model = "claude-haiku-5-5"; effort = "low"; };
      editor = { model = "claude-sonnet-5-6"; effort = "medium"; };
      engineer = { model = "claude-opus-5-6[1m]"; effort = "high"; };
      illustrator = { model = "claude-opus-5-6[1m]"; effort = "high"; };
      illustration-reviewer = { model = "claude-sonnet-5-6"; effort = "medium"; };
      reviewer = { model = "claude-opus-5-6[1m]"; effort = "medium"; };
      ponytail-reviewer = { model = "claude-sonnet-5-6"; effort = "medium"; };
      security-reviewer = { model = "claude-opus-5-6[1m]"; effort = "medium"; };
      plan-reviewer = { model = "claude-sonnet-5-6"; effort = "medium"; };
      scout = { model = "claude-haiku-5-5"; effort = "medium"; };
      ux-reviewer = { model = "claude-sonnet-5-6"; effort = "medium"; };
      writer = { model = "claude-sonnet-5-6"; effort = "medium"; };
    };
  };

  hetzner = {
    main = { model = "zai-org/GLM-5.3"; effort = "high"; };
    subagentDefault = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
    background = "Aleph-Alpha/Bienenelfe-1";
    observer = "Aleph-Alpha/Bienenelfe-1";
    observerSmart = "Aleph-Alpha/Bienenelfe-1";
    classifier = "zai-org/GLM-5.3-Flash";
    agents = {
      advisor = { model = "zai-org/GLM-5.3"; effort = "high"; };
      architect = { model = "zai-org/GLM-5.3"; effort = "high"; };
      architect-fallback = { model = "zai-org/GLM-5.3"; effort = "high"; };
      challenger = { model = "zai-org/GLM-5.3"; effort = "high"; };
      designer = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
      design-reviewer = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
      drone = { model = "Aleph-Alpha/Bienenelfe-1"; effort = "low"; };
      editor = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
      engineer = { model = "zai-org/GLM-5.3"; effort = "high"; };
      illustrator = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
      illustration-reviewer = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
      reviewer = { model = "zai-org/GLM-5.3"; effort = "high"; };
      ponytail-reviewer = { model = "zai-org/GLM-5.3"; effort = "high"; };
      security-reviewer = { model = "zai-org/GLM-5.3"; effort = "high"; };
      plan-reviewer = { model = "zai-org/GLM-5.3"; effort = "high"; };
      scout = { model = "Qwen/Qwen4-35B-A3B"; effort = "low"; };
      ux-reviewer = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
      writer = { model = "zai-org/GLM-5.3-Flash"; effort = "high"; };
    };
  };
}
