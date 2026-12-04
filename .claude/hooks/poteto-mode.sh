#!/bin/sh
root=$(jq -r '[.plugins["pstack@cursor-plugins"][]?] | (map(select(.scope == "user")) + .) | .[0].installPath // empty' "$HOME/.claude/plugins/installed_plugins.json" 2>/dev/null)
skill="$root/skills/poteto-mode/SKILL.md"
[ -n "$root" ] && [ -f "$skill" ] || exit 0
printf '이 저장소의 모든 작업은 아래 pstack poteto-mode 스킬을 따른다. 사용자 CLAUDE.md와 충돌하면 사용자 CLAUDE.md가 우선한다.\n\nBase directory for this skill: %s\n\n' "$(dirname "$skill")"
cat "$skill"
