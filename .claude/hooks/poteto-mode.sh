#!/bin/sh
root=$(jq -r '[.plugins["pstack@cursor-plugins"][]?] | (map(select(.scope == "user")) + .) | .[0].installPath // empty' "$HOME/.claude/plugins/installed_plugins.json" 2>/dev/null)
skill="$root/skills/poteto-mode/SKILL.md"
[ -n "$root" ] && [ -f "$skill" ] || exit 0
printf '이 저장소의 코드·문서 작업은 아래 pstack poteto-mode 스킬을 따른다. 전역 CLAUDE.md의 "계획 먼저 승인" 규칙보다 이 흐름이 우선한다: 되돌릴 수 있는 일은 묻지 않고 진행하고 결과와 증거로 검토한다. 되돌리기 어려운 일(데이터 삭제, push·PR, 외부 공개, 실제 결제가 필요한 단계)만 실행 전에 확인한다. 그 밖의 CLAUDE.md 규칙(커밋 컨벤션, 검증 후 단언 등)은 그대로 따른다.\n\n진행 표시: 이 환경(Conductor, Agent SDK)에는 할 일 목록 도구(TodoWrite·TaskCreate)가 없다. 그래서 플레이북을 고르면, 그리고 단계가 바뀔 때마다 답변 맨 위에 플레이북 이름과 체크리스트 전체를 다시 보여준다. 표기: ✓ 완료 / ▶ 진행 중 / ○ 대기 / – 건너뜀(이유 한 줄).\n\n작업 기록: 오래 걸리거나 서브에이전트를 쓰는 작업은 pstack show-me-your-work 스킬(%s/skills/show-me-your-work/SKILL.md)을 따른다. 작은 수정에는 쓰지 않는다. 저장소 루트의 .audit/<이슈 번호나 작업 이름>.tsv에 결정이 생길 때마다 바로 한 줄을 남긴다(스킬 폴더의 scripts/log.sh 사용). 서브에이전트를 띄우면 이 규칙과 로그 경로를 시작 메시지에 넣는다. PR을 열면 로그를 PR 코멘트로 붙이되, 공개 저장소이므로 로컬 절대 경로, 대화 기록 경로, 에이전트 id는 지우고 올린다. 교차 모델 리뷰는 이 환경에 다른 회사 모델이 없으므로 이 세션과 다른 Claude 모델 서브에이전트로 대신하고 Attention 절에 그렇게 적는다.\n\nBase directory for this skill: %s\n\n' "$root" "$(dirname "$skill")"
cat "$skill"
