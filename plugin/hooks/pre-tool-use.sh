#!/bin/sh
input=$(cat)
answer=$(printf '%s\n' "$input" | maitred hook 2>/dev/null) && {
	printf '%s' "$answer"
	exit 0
}
case $input in
*xcodebuild* | *tuist* | *gradle* | *emulator* | *simctl*) ;;
*) exit 0 ;;
esac
if command -v maitred >/dev/null 2>&1; then
	why="maitred 플러그인: maitred hook이 실패해 이 명령을 판정하지 않고 그대로 실행합니다. maitred --version으로 플러그인과 버전이 맞는지 확인하세요."
else
	why="maitred 플러그인: PATH에 maitred가 없어 이 명령을 줄 세우지 않고 그대로 실행합니다. maitred를 설치하고 Claude Code를 띄우는 셸의 PATH에 넣으세요."
fi
printf '{"systemMessage":"%s","hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"%s"}}\n' "$why" "$why"
