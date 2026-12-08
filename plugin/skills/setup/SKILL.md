---
name: setup
description: 이 맥에서 maitred가 쓸 작업을 고르고 평소 앱 몫을 재서 메모리 예산을 정한다. maitred setup을 --dry-run으로 먼저 돌려 숫자를 보여 주고, 사용자가 동의하면 config에 쓴다. "maitred 설정", "maitred 예산 다시 재기", "/setup" 같은 요청에 쓴다.
---

# maitred setup

`maitred setup`을 부르는 얇은 래퍼다. 탐지, 측정, 예산 계산, config 쓰기는 모두 CLI가 한다. 숫자를 직접 계산하거나 config 파일을 고치지 않는다. 규칙은 저장소의 `docs/setup.md`에 있다.

1. `command -v maitred`로 설치를 확인한다. 없으면 maitred가 PATH에 없다고 알리고 멈춘다.
2. `maitred setup --dry-run`을 돌린다. 사용자가 고를 작업을 말했으면 `--use 작업,작업`을 붙인다(`ios-build`, `ios-sim`, `gradle-build`, `android-emu`). 메모리를 5초 간격으로 3번 읽어 10초쯤 걸린다.
3. stdout의 보고를 요약한다. 고른 작업, 평소 앱 몫과 세 번 읽은 값, 예산 식, `이 맥:` 줄을 그대로 옮긴다.
4. stderr에 `maitred setup: 주의:` 줄이 있으면 그 줄을 그대로 보이고 뜻을 설명한다. 평소 앱 몫이 메모리의 절반을 넘거나 고른 작업이 예산에 하나도 들어가지 않는다는 뜻이다. 다른 빌드나 에이전트 세션이 도는 동안 재서 평소 앱 몫이 크게 잡혔을 수 있다. 그대로 쓰면 예산이 작아져 빌드가 오래 기다린다. 빌드와 에이전트가 모두 쉴 때 다시 돌리기를 권한다.
5. 사용자에게 config에 쓸지 묻는다. 동의하면 같은 플래그에서 `--dry-run`만 빼고 다시 돌린다. 이때 메모리를 다시 읽으므로 숫자가 조금 다를 수 있다. 마지막 줄의 config 경로와 쓴 값을 보고한다.
6. exit 1이면 stderr를 그대로 보이고 멈춘다. seat가 돌거나 기다리는 동안에는 재지 않고, 모르는 작업이나 형식이 틀린 config도 exit 1이다.

빌드 비용은 기본값과 seat가 쌓은 기록을 쓴다. 이 프로젝트에서 실제로 재고 싶다고 하면 `maitred setup --measure <작업> -- <빌드 명령>`을 안내한다. 명령은 seat로 줄을 서서 돌고 몇 분 걸릴 수 있다. 사용자가 원할 때만 돌리고, `--dry-run`과 같이 쓰지 않는다.
