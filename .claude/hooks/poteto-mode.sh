#!/bin/sh
root=$(jq -r '[.plugins["pstack@cursor-plugins"][]?] | (map(select(.scope == "user")) + .) | .[0].installPath // empty' "$HOME/.claude/plugins/installed_plugins.json" 2>/dev/null)
skill="$root/skills/poteto-mode/SKILL.md"
[ -n "$root" ] && [ -f "$skill" ] || exit 0
printf '이 저장소의 코드·문서 작업은 아래 pstack poteto-mode 스킬을 따른다. 전역 CLAUDE.md의 "계획 먼저 승인" 규칙보다 이 흐름이 우선한다: 되돌릴 수 있는 일은 묻지 않고 진행하고 결과와 증거로 검토한다. 되돌리기 어려운 일(데이터 삭제, push·PR, 외부 공개, 실제 결제가 필요한 단계)만 실행 전에 확인한다. 그 밖의 CLAUDE.md 규칙(커밋 컨벤션, 검증 후 단언 등)은 그대로 따른다.\n\n진행 표시: 이 환경(Conductor, Agent SDK)에는 할 일 목록 도구(TodoWrite·TaskCreate)가 없다. 그래서 플레이북을 고르면, 그리고 단계가 바뀔 때마다 답변 맨 위에 플레이북 이름과 체크리스트 전체를 다시 보여준다. 표기: ✓ 완료 / ▶ 진행 중 / ○ 대기 / – 건너뜀(이유 한 줄).\n\nBase directory for this skill: %s\n\n' "$(dirname "$skill")"
cat "$skill"
