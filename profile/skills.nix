# Pinned as plain flake inputs rather than plugins, so only the SKILL.md files load
# and no repository's always-on hooks come with them.
{ inputs, pkgs }:
let
  skills = "${inputs.mattpocock-skills}/skills";
  setup = "If not, tell the user to run `/setup-matt-pocock-skills`.";
  # Drops only the editor's final newline; the search texts depend on their exact newlines.
  patchText = name: pkgs.lib.escapeShellArg (pkgs.lib.removeSuffix "\n" (builtins.readFile ./skill-patches/${name}));
  # Copies an upstream skill directory and edits the copy; --replace-fail makes an upstream
  # rewording break the build instead of leaving the old text in place.
  patched = src: script: pkgs.runCommand "${builtins.unsafeDiscardStringContext (baseNameOf src)}-skill" { } ''
    cp -r -- ${src} "$out"
    chmod -R u+w -- "$out"
    cd "$out" || exit
    ${script}
  '';
in {
  grill-me = "${skills}/productivity/grill-me";
  # Called by grill-me, triage, wayfinder and improve-codebase-architecture.
  grilling = patched "${skills}/productivity/grilling" ''
    substituteInPlace SKILL.md \
      --replace-fail 'dispatch a sub-agent with a fresh context window to find it;' 'find it: read the files a decision turns on yourself and send sweeps to a `scout` agent;'
  '';
  # Replaces the bundled /code-review; the bundled one stays reachable as /review.
  code-review = patched "${skills}/engineering/code-review" ''
    substituteInPlace SKILL.md \
      --replace-fail '${setup}' 'If not, ask the user.' \
      --replace-fail ', fetched via the workflow in the tracker doc.' ', fetched from the issue tracker.' \
      --replace-fail 'under `docs/`, `specs/`, or `.scratch/` matching' 'under `docs/` or `specs/` matching' \
      --replace-fail ' Under 400 words."' '"'
  '';
  wayfinder = patched "${skills}/engineering/wayfinder" ''
    substituteInPlace SKILL.md \
      --replace-fail $'${setup} Consult the tracker doc\'s "Wayfinding operations" section for how _this_ repo expresses them. If no tracker has been provided, default to the local-markdown tracker.' 'If not, or if it is unclear how _this_ repo expresses them there, ask the user.' \
      --replace-fail 'twice, for "grilling" and "domain-modeling"' 'with "grilling"' \
      --replace-fail ', capturing its findings on a throwaway `research/<name>` branch with a context pointer from the ticket. Push the branch but open no PR: it is never merged.' ', and record the cited findings it reports on the ticket.'
  '';
  to-spec = patched "${skills}/engineering/to-spec" ''
    substituteInPlace SKILL.md \
      --replace-fail '${setup}' 'If not, ask the user.' \
      --replace-fail "Use the project's domain glossary vocabulary throughout the spec, and respect any ADRs in the area you're touching." "Search claude-mem for the project terms and past decisions in the area you're touching; use those terms throughout the spec and respect those decisions."
  '';
  to-tickets = patched "${skills}/engineering/to-tickets" ''
    substituteInPlace SKILL.md \
      --replace-fail 'edges as text in one file per ticket locally, or ' "" \
      --replace-fail '${setup}' 'If not, ask the user.' \
      --replace-fail "Ticket titles and descriptions should use the project's domain glossary vocabulary, and respect ADRs in the area you're touching." "Search claude-mem for the project terms and past decisions in the area you're touching; ticket titles and descriptions should use those terms and respect those decisions." \
      --replace-fail ${patchText "to-tickets-publish.md"} 'Publish the approved tickets to the issue tracker, one issue per ticket' \
      --replace-fail $' (tracker doc\'s operation)' "" \
      --replace-fail ${patchText "to-tickets-local-template.md"} ""
  '';
  implement = "${skills}/engineering/implement";
  tdd = patched "${skills}/engineering/tdd" ''
    substituteInPlace SKILL.md \
      --replace-fail $'read `GLOSSARY.md` (if it exists) so test names and interface vocabulary match the project\'s domain language, and respect ADRs in the area you\'re touching.' $'search claude-mem for the project terms and past decisions in the area you\'re touching, so test names and interface vocabulary match the project\'s domain language and respect those decisions.'
  '';
  research = patched "${skills}/engineering/research" ''
    substituteInPlace SKILL.md \
      --replace-fail 'capture the findings as a Markdown file in the repo' 'report the cited findings in the reply' \
      --replace-fail $'2. Write the findings to a single Markdown file, citing each claim\'s source.' $'2. Report the findings in the final reply, citing each claim\'s source. Write no file into the repository.' \
      --replace-fail ${patchText "research-save-step.md"} ""
  '';
  prototype = "${skills}/engineering/prototype";
  triage = patched "${skills}/engineering/triage" ''
    rm -- OUT-OF-SCOPE.md
    substituteInPlace SKILL.md \
      --replace-fail ' (see the issue-tracker config)' ' (ask the user when unsure)' \
      --replace-fail 'per the tracker config.' 'through the issue tracker.' \
      --replace-fail '(the tracker config defines who counts as external)' '(ask the user who counts as external, unless they already said)' \
      --replace-fail ${patchText "triage-out-of-scope-link.md"} "" \
      --replace-fail '${setup}' 'If not, ask the user.' \
      --replace-fail "Explore the codebase using the project's domain glossary, respecting ADRs in the area." "Search claude-mem for the project terms and past decisions in the area, and explore the codebase using those terms." \
      --replace-fail '(b) **prior rejection**: read `.out-of-scope/*.md` and surface any that resembles this request.' '(b) **prior rejection**: search claude-mem and the closed `wontfix` issues for a rejected request that resembles this one, and surface it.' \
      --replace-fail 'twice, for "grilling" and "domain-modeling", and grill it into shape a round of questions at a time, sharpening domain terms and updating `GLOSSARY.md`/ADRs inline as decisions land.' 'with "grilling", and grill it into shape a round of questions at a time, sharpening domain terms as decisions land.' \
      --replace-fail ' Point to where it lives; do **not** write to `.out-of-scope/` (that KB is for *rejected* requests, not built ones).' ' Point to where it lives.' \
      --replace-fail 'write to `.out-of-scope/`, link to it from a comment, then close ([OUT-OF-SCOPE.md](OUT-OF-SCOPE.md)).' 'give the reason in a comment, then close.'
  '';
  humanizer = "${inputs.humanizer}";
  # The skills only; the repository's always-on plugin hook is not installed.
  ponytail = "${inputs.ponytail}/skills/ponytail";
  ponytail-review = "${inputs.ponytail}/skills/ponytail-review";
  # The chat skill only; caveman-commit, caveman-compress and the repository's proxy stay out.
  caveman = "${inputs.caveman}/skills/caveman";
  i-have-adhd = "${inputs.i-have-adhd}/skills/i-have-adhd";
  codebase-design = patched "${skills}/engineering/codebase-design" ''
    substituteInPlace DESIGN-IT-TWICE.md \
      --replace-fail 'and GLOSSARY.md vocabulary in the brief' 'and the project terms from claude-mem in the brief'
  '';
  improve-codebase-architecture = patched "${skills}/engineering/improve-codebase-architecture" ''
    substituteInPlace HTML-REPORT.md \
      --replace-fail '**ADR callout**' '**Past-decision callout**' \
      --replace-fail 'a single self-contained HTML file in the OS temp directory.' 'a single self-contained HTML file.'
    substituteInPlace SKILL.md \
      --replace-fail 'The domain language in `GLOSSARY.md` gives names to good seams; ADRs in `docs/adr/` record decisions this command should not re-litigate.' 'The project terms in claude-mem give names to good seams; the past decisions it holds are not for this command to re-litigate.' \
      --replace-fail $'Read the project\'s domain glossary (`GLOSSARY.md`) and any ADRs in the area you\'re touching first.' "Search claude-mem for the project terms and past decisions in the area you're touching first." \
      --replace-fail '**Use GLOSSARY.md vocabulary for the domain,' '**Use the project terms from claude-mem for the domain,' \
      --replace-fail 'If `GLOSSARY.md` defines "Order,"' 'If the project term is "Order,"' \
      --replace-fail $'**ADR conflicts**: if a candidate contradicts an existing ADR, only surface it when the friction is real enough to warrant revisiting the ADR. Mark it clearly in the card (e.g. a warning callout: _"contradicts ADR-0007, but worth reopening because…"_). Don\'t list every theoretical refactor an ADR forbids.' $'**Past-decision conflicts**: if a candidate contradicts a past decision recorded in claude-mem, only surface it when the friction is real enough to warrant revisiting it. Mark it clearly in the card (e.g. a warning callout: _"contradicts the decision to keep billing synchronous, but worth reopening because…"_). Don\'t list every theoretical refactor a past decision forbids.' \
      --replace-fail 'Side effects happen inline as decisions crystallize; call the Skill tool with "domain-modeling" to keep the domain model current as you go:' 'As decisions crystallize (claude-mem records the session):' \
      --replace-fail $'**Naming a deepened module after a concept not in `GLOSSARY.md`?** Add the term to `GLOSSARY.md`. Create the file lazily if it doesn\'t exist.' '**Naming a deepened module after a concept with no project term?** Define the term in one sentence.' \
      --replace-fail 'Update `GLOSSARY.md` right there.' 'State the sharpened meaning right there.' \
      --replace-fail $'Offer an ADR, framed as: _"Want me to record this as an ADR so future architecture reviews don\'t re-suggest it?"_ Only offer when' $'State the rejection and its reason in one sentence, so claude-mem keeps it and future architecture reviews don\'t re-suggest it. Only do this when' \
      --replace-fail 'Write a self-contained HTML file to the OS temp directory so nothing lands in the repo. Resolve the temp dir from `$TMPDIR`, falling back to `/tmp` (or `%TEMP%` on Windows), and write to `<tmpdir>/architecture-review-<timestamp>.html` so each run gets a fresh file. Open it for the user (`xdg-open <path>` on Linux, `open <path>` on macOS, `start <path>` on Windows) and tell them the absolute path.' 'Write a self-contained HTML file to `~/.cache/architecture-review/architecture-review-<timestamp>.html`, so nothing lands in the repo and each run gets a fresh file. The session cannot open a browser and its `/tmp` is private, so tell the user the path of the file on the host, `~/.cache/claude-jail/architecture-review/architecture-review-<timestamp>.html`, to open themselves.'
  '';
  # The skill only; its subagents are not installed.
  impeccable = patched "${inputs.impeccable}/.claude/skills/impeccable" ''
    substituteInPlace SKILL.md \
      --replace-fail 'follow its directives and do not rerun it.' $'follow its directives and do not rerun it. The project\'s design files (PRODUCT.md, DESIGN.md and `.impeccable/`) belong under `~/.cache/claude-design/<project>/`, where `<project>` is the repository\'s directory name, never in the repository. When `context` reports them missing, read them from there, and have init and document write there instead of the repository.'
  '';
  # Reads the pinned rules file instead of fetching the latest one on each review.
  # --replace-fail makes an upstream rewording break the build instead of leaving the fetch in place.
  web-design-guidelines = pkgs.runCommand "web-design-guidelines-skill" { } ''
    mkdir -- "$out"
    cp -- ${inputs.vercel-agent-skills}/skills/web-design-guidelines/SKILL.md "$out/SKILL.md"
    cp -- ${inputs.web-interface-guidelines}/command.md "$out/command.md"
    chmod u+w -- "$out/SKILL.md"
    substituteInPlace "$out/SKILL.md" \
      --replace-fail "1. Fetch the latest guidelines from the source URL below" "1. Read the guidelines file named below" \
      --replace-fail "Fetch fresh guidelines before each review:" "Read the guidelines before each review:" \
      --replace-fail "https://raw.githubusercontent.com/vercel-labs/web-interface-guidelines/main/command.md" "$out/command.md" \
      --replace-fail "Use WebFetch to retrieve the latest rules. The fetched content contains" "Read it with the Read tool. It contains" \
      --replace-fail "1. Fetch guidelines from the source URL above" "1. Read the guidelines file named above" \
      --replace-fail "fetched guidelines" "guidelines"
  '';
}
