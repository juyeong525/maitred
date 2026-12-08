# 훅이 맨 빌드 명령을 막는 방법

> 이슈 #10 · 플러그인 파일은 [`plugin/`](../plugin), 판정표는 [`tests/hook.rs`](../tests/hook.rs)에 있다.

Claude Code 플러그인 `maitred`는 PreToolUse 훅 하나와 `/maitred:setup` 스킬 하나를 담는다. 에이전트가 Bash 도구로 맨 `xcodebuild`, `tuist`, `gradlew`, `emulator`, `simctl boot`를 실행하려 하면 훅이 그 호출을 막는다. 막을 때는 `maitred seat`로 감싼 명령을 그대로 돌려준다. 에이전트는 그 명령을 다시 실행하면 된다.
CLAUDE.md에 "빌드는 maitred로" 하고 글로 부탁하면 에이전트가 잊는다. 그래서 PRD 6.0의 원칙대로 훅으로 강제한다.

## 설치

1. maitred CLI를 Claude Code가 보는 PATH에 둔다. brew formula(#12) 전에는 저장소에서 `cargo install --locked --path .`로 `~/.cargo/bin`에 깐다.
2. 플러그인을 깐다. Claude Code 2.1.275부터는 한 줄이다.

	```sh
	claude plugin install maitred --marketplace juyeong525/maitred
	```

	예전 Claude Code에서는 `/plugin marketplace add juyeong525/maitred`로 마켓플레이스를 더한 뒤 `/plugin install maitred@maitred`를 실행한다.
3. Claude Code 세션을 새로 시작한다. 훅은 세션이 시작될 때 읽힌다.

체크아웃에서 바로 시험하려면 `claude --plugin-dir plugin`으로 띄운다.

맨 빌드 명령을 막는 다른 PreToolUse 훅(개인 가드 등)이 이미 있으면, 이 플러그인을 켜기 전에 그 훅을 끄거나 `maitred seat`로 시작하는 명령을 통과시키게 고친다. 두 훅이 같은 명령을 막으면 에이전트는 서로 다른 대체 명령을 받는다. 다른 훅의 대체 명령(다른 래퍼나 잠금)을 따르면 그 빌드는 maitred 예산 밖에서 돌고, maitred는 그 빌드를 세지 못한다. maitred의 대체 명령을 다른 훅이 다시 막으면 빌드는 아예 돌 수 없다.

훅은 플러그인을 켠 모든 저장소의 모든 세션에 건다. 예산이 맥에 하나라서다([PRD 6.2](PRD.md#62-핵심-기능) 1번). 어떤 저장소만 막으면 나머지 워크트리의 빌드가 예산 밖에서 돌고, 막힌 쪽은 그만큼 늦게 들어간다. 한 저장소에서만 쓰려면 `--scope project`로 깐다.

## 판정은 셸 토큰으로 한다

훅은 Bash 도구에 들어온 명령 글자를 셸처럼 읽어 단순 명령으로 나눈다. 단순 명령마다 명령 자리에 있는 단어 하나만 본다. 글자가 명령에 들어 있는지는 보지 않는다.

명령 자리는 아래 자리다.

- 명령 글자의 처음, 그리고 줄바꿈, `;`, `&`, `&&`, `||`, `|`, `|&`, `(`, `)` 뒤
- `$( )`와 백틱 안의 처음. 큰따옴표 안의 `$( )`도 bash가 실행하므로 명령 자리다.
- 셸 키워드와 내장 명령 뒤. `if`, `then`, `else`, `elif`, `do`, `while`, `until`, `!`, `{`, `}`, `exec`, `command`, `builtin`, `time`가 여기에 든다.
- `NAME=값` 대입 뒤
- 실행 래퍼와 그 옵션 뒤. `env`, `sudo`, `nohup`, `nice`, `timeout`, `caffeinate`, `xcrun`, `arch`, `xargs`, `script`, `/usr/bin/time`, `mise exec --`가 여기에 든다.
- `sh`, `bash`, `zsh`, `dash`, `ksh`에 `-c`로 넘긴 문자열 안
- `-c` 없이 그 셸에 넘긴 스크립트 이름. `sh gradlew build`는 `gradlew build`로 판정한다. `gradlew`에 실행 권한이 없을 때 에이전트가 쓰는 형태다.

명령 자리가 아닌 단어는 데이터다. 그래서 아래 명령은 통과한다.

```sh
git commit -m "fix: xcodebuild를 직접 부르면 겹친다"
grep -rn "tuist generate" docs
echo 'xcodebuild build'
ls   # xcodebuild build
cat > notes.md <<'EOF'
xcodebuild test -scheme App
EOF
```

`2>&1`, `> log`처럼 리다이렉션과 그 대상도 명령이 아니다. 따옴표 없는 구분자의 heredoc 본문에 든 `$( )`와 백틱은 bash가 실행하므로 명령으로 본다. 닫히지 않은 따옴표는 글자 끝까지 한 단어로 읽고, 그 앞의 명령은 그대로 판정한다. 판정이 셸 문법 오류로 멈추는 일은 없다.

`xcrun -f xcodebuild`와 `command -v xcodebuild`는 경로를 찾을 뿐 실행하지 않으므로 통과한다.

## 막는 명령과 작업

명령 이름은 경로를 뗀 이름으로 맞춘다. `./gradlew`, `/Applications/Xcode.app/Contents/Developer/usr/bin/xcodebuild`, `$ANDROID_HOME/emulator/emulator`도 막는다. 표는 [`src/hook/mod.rs`](../src/hook/mod.rs)의 `RULES` 하나에 있다.

| 명령 | 막는 경우 | 작업 | `--device` |
| --- | --- | --- | --- |
| `xcodebuild` | 아래 읽기 전용 옵션이 하나도 없을 때 | `ios-build` | `-destination` 값들 중 첫 `id=` |
| `tuist` | 첫 인자가 `build`, `cache`, `clean`, `fetch`, `generate`, `graph`, `install`, `run`, `scaffold`, `test`, `xcodebuild` 중 하나일 때 | `ios-build` | 없음 |
| `gradlew`, `gradle` | `--version`, `-v`, `--help`, `-h`, `-?`, `--stop`, `--status`가 하나도 없을 때 | `gradle-build` | 없음 |
| `emulator` | `-avd <AVD>`나 `@<AVD>`로 AVD를 줄 때 | `android-emu` | 그 AVD 이름 |
| `simctl` | `boot <UDID>`, 또는 꺼져 있으면 켜는 `bootstatus <UDID> -b`일 때. 보통 `xcrun simctl`로 부른다 | `ios-sim` | 그 UDID |

- `xcodebuild`의 읽기 전용 옵션은 `-version`, `-list`, `-showsdks`, `-showBuildSettings`, `-showdestinations`, `-showTestPlans`, `-help`, `-usage`, `-checkFirstLaunchStatus`다. 빌드하지 않는 조회라 줄을 세울 이유가 없다.
- `-destination 'platform=iOS Simulator,id=<UDID>'`와 `-destination id=<UDID>`는 `--device <UDID>`가 된다. 그래야 빌드가 켠 시뮬레이터를 [빌려 쓰기](borrow.md)가 빌드 뒤에 끈다. `name=`이나 `generic/platform=`은 기기를 정하지 않으므로 `--device`를 붙이지 않는다.
- `tuist`의 동사 목록은 기존 개인 가드에서 옮기고 `xcodebuild`를 더했다. `graph`, `clean`, `scaffold`가 메모리를 얼마나 쓰는지는 재지 않았다 **(가정)**.
- `gradlew`는 `tasks`나 `help`도 막는다. 빌드하지 않는 태스크도 GradleDaemon을 띄운다. seat로 돌려야 seat가 끝날 때 남은 데몬을 기록하고 예산에 센다([seat 설계](seat.md#남은-데몬도-예산에-센다)). #2에서 빌드를 마친 GradleDaemon은 5.6~6.0GB였다([실측](memory-measurement.md#gradle-빌드와-데몬)). 데몬 없이 끝나는 옵션만 통과시킨다.
- `emulator -list-avds`처럼 AVD를 주지 않은 호출은 기기를 켜지 않으므로 통과한다. `simctl`의 `list`, `shutdown`, `install`도 통과한다.

## 막을 때 다시 실행할 명령을 준다

훅은 원래 명령 글자에서 막은 단순 명령 앞에만 `maitred seat [--device <ID>] <작업> -- `를 끼운다. 나머지 글자는 바이트 하나 바꾸지 않는다. 끼우는 자리는 셸 키워드와 `NAME=값` 대입 뒤, 실행 래퍼 앞이다.

| 원래 명령 | 다시 실행할 명령 |
| --- | --- |
| `cd ios && xcodebuild test -scheme App \| xcpretty` | `cd ios && maitred seat ios-build -- xcodebuild test -scheme App \| xcpretty` |
| `xcodebuild test -destination 'platform=iOS Simulator,id=<UDID>'` | `maitred seat --device <UDID> ios-build -- xcodebuild test -destination 'platform=iOS Simulator,id=<UDID>'` |
| `emulator -avd Pixel_9_Pro -no-window &` | `maitred seat --device Pixel_9_Pro android-emu -- emulator -avd Pixel_9_Pro -no-window &` |
| `xcrun simctl boot <UDID>` | `maitred seat --device <UDID> ios-sim -- xcrun simctl boot <UDID>` |
| `time xcodebuild build` | `time maitred seat ios-build -- xcodebuild build` |
| `DEVELOPER_DIR=/x xcodebuild build` | `DEVELOPER_DIR=/x maitred seat ios-build -- xcodebuild build` |
| `sudo xcodebuild build` | `maitred seat ios-build -- sudo xcodebuild build` |
| `sh -c "xcodebuild build"` | `maitred seat ios-build -- sh -c "xcodebuild build"` |
| `sh gradlew build` | `maitred seat gradle-build -- sh gradlew build` |
| `xcrun simctl boot "$UDID"` | `maitred seat --device "$UDID" ios-sim -- xcrun simctl boot "$UDID"` |
| `out=$(xcodebuild build)` | `out=$(maitred seat ios-build -- xcodebuild build)` |

- `time`, `exec`, `!`은 실행 파일이 아니라 셸 문법이라 seat 밖에 둔다. `maitred seat -- exec ...`는 실행할 수 없다.
- `NAME=값` 대입은 seat 밖에 둔다. seat는 `NAME=값`을 명령으로 실행하려 한다. 대입은 seat를 거쳐 명령까지 그대로 넘어간다.
- 실행 래퍼는 seat 안에 둔다. `sudo`가 밖이면 seat가 root로 돌아 root의 상태 폴더를 쓰고, 예산이 둘로 갈린다. `timeout`이 밖이면 줄에서 기다린 시간까지 제한 시간에 든다.
- `sh -c` 문자열 안에서 막을 명령을 찾으면 `sh -c` 명령 전체를 seat로 감싼다. 문자열 안에 막을 명령이 여럿이면 첫 명령의 작업을 쓴다. `sh gradlew build`처럼 스크립트를 넘긴 명령도 `sh`부터 감싼다.
- 기기 값이 `$UDID`나 `${UDID}` 같은 변수면 `--device "$UDID"`처럼 큰따옴표에 넣는다. 셸이 원래 명령과 같은 값으로 펼친다. 작은따옴표로 감싸면 seat가 `$UDID`라는 글자를 기기로 찾다가 exit 1로 끝나고 빌드가 돌지 않는다.
- 기기 값에 `$( )`나 백틱이 들어 있으면 `--device`를 붙이지 않는다. `--device`에 같은 치환을 넣으면 그 명령이 두 번 돈다. `xcrun simctl create`라면 시뮬레이터가 둘 생기고 두 결과가 다를 수 있다. 이때 빌드는 줄을 서지만, seat가 기기를 잡지 않으므로 빌드가 켠 시뮬레이터를 [빌려 쓰기](borrow.md)가 끄지 않는다.

막는 응답은 `permissionDecision: "deny"`와 이유다. 이유는 Claude가 읽는다. 이유에는 막은 명령 이름, 다시 실행할 명령, seat가 자리를 기다릴 수 있으니 Bash 도구의 timeout을 넉넉히 주거나 `run_in_background`로 돌리라는 안내가 들어간다.

훅은 `allow`를 내지 않는다. `allow`는 Claude Code의 권한 확인을 건너뛴다. 막지 않을 때는 아무것도 출력하지 않고, 권한 확인은 평소대로 돈다. 명령을 고쳐 쓰는 `updatedInput`도 쓰지 않는다. 고쳐 쓴 명령이 몰래 줄에서 기다리면, 에이전트는 Bash 도구의 기본 timeout 2분에 걸려도 이유를 모른다.

## 이미 seat 안에 있는 명령은 통과한다

명령 자리의 단어가 `maitred`이면 그 단순 명령 전체를 통과시킨다. `maitred seat ... --`와 `maitred setup --measure ... --` 뒤의 명령은 seat 안에서 돈다. `sh -c` 문자열도 마찬가지다.

```sh
maitred seat --device <UDID> ios-build -- xcodebuild test -destination id=<UDID>
maitred seat ios-build -- sh -c "xcodebuild build && xcodebuild test"
```

같은 단순 명령 안에서만 통과한다. `maitred seat ios-build -- xcodebuild build && xcodebuild test`에서 `&&` 뒤의 `xcodebuild test`는 seat 밖에서 돌므로 막는다. 환경 변수 표식(`MAITRED_SEATED=1 xcodebuild build`)으로는 통과하지 못한다. seat의 중첩 판정이 환경 변수가 아니라 프로세스 그룹을 보는 것과 같은 이유다([seat 설계](seat.md#seat-안의-seat는-줄을-서지-않는다)).

## 훅이 돌지 못하면 막지 않고 경고한다

플러그인의 훅은 [`plugin/hooks/pre-tool-use.sh`](../plugin/hooks/pre-tool-use.sh)를 부르고, 이 스크립트가 `maitred hook`을 부른다. 판정은 모두 `maitred hook`이 한다. 스크립트는 실패를 다루기만 한다.

| 상황 | 결과 |
| --- | --- |
| `maitred hook`이 막을 명령을 찾음 | 막는다 |
| `maitred hook`이 막을 명령을 찾지 못함 | 아무것도 출력하지 않는다 |
| PATH에 `maitred`가 없음 | 막지 않는다. 명령 글자에 `xcodebuild`, `tuist`, `gradle`, `emulator`, `simctl`이 있으면 경고한다 |
| `maitred hook`이 0이 아닌 코드로 끝남 | 막지 않는다. 위와 같은 글자가 있으면 경고한다 |
| 훅 입력이 JSON 객체가 아님 | `maitred hook`이 막지 않고 경고한다 |

경고는 `systemMessage`(사용자에게)와 `additionalContext`(에이전트에게) 두 곳에 같은 문장으로 간다. Claude Code는 훅의 `systemMessage`를 메인 대화의 호출에서만 사용자에게 보인다. 서브에이전트에게는 `additionalContext`가 간다.

막지 않는 쪽을 고른 이유는 다시 실행할 명령도 `maitred`라서다. maitred가 없을 때 막으면 에이전트는 빌드를 아예 할 수 없다. 반대로 말없이 통과시키면 강제가 꺼진 것을 아무도 모른다. 그래서 통과시키되 빌드 명령일 때만 매번 경고한다. 모든 Bash 호출마다 경고하면 `ls`에도 경고가 떠서 사용자가 플러그인을 끈다.

`maitred hook`의 종료 코드는 Claude Code에 그대로 넘기지 않는다. Claude Code는 종료 코드 2를 막기로 읽는다. `hook` 명령을 모르는 다른 버전의 maitred는 clap 사용법 오류로 2를 낸다. 그대로 넘기면 모든 Bash 호출이 막힌다.

## 한계

- 사람이 터미널에서 친 명령과 Cursor 같은 다른 에이전트의 명령은 막지 못한다. 그 빌드를 maitred가 어떻게 알아차릴지는 [PRD 6.4](PRD.md#64-가정과-열린-질문)의 우회 경로 질문이고, 사람용 셸 함수와 Cursor 플러그인은 2차다.
- 훅은 Bash 도구에 들어온 글자만 본다. 스크립트, Makefile, npm 스크립트, fastlane 레인 안에서 부르는 빌드는 보지 못한다. `bash build.sh`, `npx react-native run-android`, `flutter run`은 통과한다. RN과 Flutter의 자원 묶음은 2차다.
- `eval`, `source`, 변수에 담은 명령(`$BUILD`), 셸에 heredoc으로 먹인 명령(`sh <<EOF`)은 보지 못한다.
- `-destination`이 여럿이면 값들 중 첫 `id=`만 `--device`로 쓴다. seat 하나는 기기 하나만 잡는다.
- 기기 값의 `$`는 작은따옴표 안에 있었어도 `--device`에서는 변수로 펼친다. 기기 값에 큰따옴표나 백슬래시가 섞인 변수 식은 `--device`를 붙이지 않는다.
- `simctl boot`에 UDID 대신 이름을 주면 그 이름을 `--device`로 넘긴다. seat는 시뮬레이터 이름을 받지 않으므로, 다시 실행한 seat는 명령을 실행하지 않고 exit 1로 끝난다([seat 설계](seat.md#실기기를-찾는-방법)).
- Gradle의 기기 테스트(`connectedAndroidTest`)는 `--device`를 채우지 않는다. 기기를 잠그려면 seat에 `--device`를 직접 준다.
- `open -a Simulator`나 Xcode 화면에서 켠 시뮬레이터는 모른다.
- `$( )` 안의 `case` 패턴에 쓴 `)`, 그리고 프로세스 치환 `<( )`은 bash와 다르게 읽는다. 그 뒤에 오는 단어를 다른 명령으로 판정할 수 있다.
- 64단계보다 깊게 겹친 `$( )`와 백틱 안은 보지 않는다. 판정이 스택을 넘치지 않게 하려는 제한이다.

## `/maitred:setup` 스킬

[`plugin/skills/setup/SKILL.md`](../plugin/skills/setup/SKILL.md)는 `maitred setup`을 부르는 얇은 래퍼다. `--dry-run`으로 먼저 돌려 숫자를 보이고, 사용자가 동의하면 `--dry-run` 없이 다시 돌려 config에 쓴다. stderr에 `주의:`가 나오면 바쁜 때 잰 값일 수 있다고 설명하고, 빌드와 에이전트가 쉴 때 다시 돌리기를 권한다. 빌드 비용을 재고 싶다고 하면 `--measure`를 안내한다. 재는 규칙은 [setup](setup.md)에 있다.

## 테스트

`tests/hook.rs`는 실제 바이너리에 훅 JSON을 넣어 판정을 확인한다. 기존 개인 가드의 판정표 50건 중 그 저장소의 Makefile 타깃을 다룬 `make` 3건을 뺀 47건을 옮겼다. 옛 도구의 명령은 `maitred` 명령으로, 저장소 이름은 `App`으로 바꿨다. 새 명령과 셸 문법 사례를 더했고, 막은 명령마다 다시 실행할 명령을 다시 넣으면 통과하는지도 확인한다. 기기 값이 변수나 치환인 명령과 `sh gradlew build`는 다시 실행할 명령을 임시 상태 폴더에서 가짜 `xcrun`, `adb`, `emulator`, `xcodebuild`로 실제로 돌려, seat가 기기를 찾고 명령을 실행하는지 본다.
`tests/plugin.rs`는 플러그인 파일의 JSON과 `pre-tool-use.sh`의 실패 처리를 확인한다. 플러그인 형식은 `claude plugin validate --strict plugin`으로도 확인할 수 있다.
