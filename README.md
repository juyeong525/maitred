# maitred
> **maitred** = 식당 지배인(maître d'). 맥에 자리(메모리)가 있을 때만 빌드를 들여보내고, 오래 앉아 있는 손님(시뮬레이터·에뮬레이터·Metro 등)은 안 쓰면 비켜 주게 하는, 로컬 맥 전체에 하나뿐인 메모리 인식 큐.

Seats your builds when your Mac has room — a local, memory-aware queue for parallel worktree agents (iOS · Android · cross-platform)

- 제품 요구사항: [docs/PRD.md](docs/PRD.md)
- 메모리 숫자 실측 보고서: [docs/memory-measurement.md](docs/memory-measurement.md)
- `seat`가 자리를 정하는 방법과 설정: [docs/seat.md](docs/seat.md)
- `status`가 보여 주는 것과 `--json` 형식: [docs/status.md](docs/status.md)
- 시뮬레이터와 에뮬레이터를 빌려 주고 끄는 규칙: [docs/borrow.md](docs/borrow.md)
- `setup`이 쓸 작업을 고르고 예산을 정하는 방법: [docs/setup.md](docs/setup.md)
- Claude Code 훅이 맨 빌드 명령을 막는 규칙과 설치: [docs/hook.md](docs/hook.md)

## 명령

| 명령 | 하는 일 |
| --- | --- |
| `maitred seat [--device <ID>] <작업> -- <명령>` | 자리가 나면 명령을 실행하고, 없으면 기다린다. `--device`는 실기기, 시뮬레이터(UDID), 에뮬레이터(AVD 이름) 하나를 잡는다. maitred가 켠 시뮬레이터와 에뮬레이터는 빌드가 끝나거나 유휴 30분이 지나면 끈다 |
| `maitred queue` | 기다리는 작업과 기다리는 이유를 줄 순서대로 보여 준다 |
| `maitred status [--json]` | 예산, 앉은 작업, 대기 작업, 남은 데몬, 켜 둔 시뮬레이터와 에뮬레이터, 작업 비용을 보여 준다. `--json`은 에이전트용이다 |
| `maitred clean` | 해제된 워크트리의 캐시와 유휴 기준 시간이 지난 시뮬레이터·에뮬레이터를 미리 보고, `--delete`로 지우고 끈다. `--costs`는 기록된 작업 비용을 다룬다 |
| `maitred setup [--use <작업,...>] [--dry-run] [--measure <작업> -- <명령>]` | 맥마다 한 번 돌린다. 깔린 것과 최근 30일 안에 쓴 것으로 작업을 고르고, 평소 앱 몫을 3번 재서 예산을 정하고, 동시에 들어가는 작업 수를 보고한다. config에는 `usual_apps`만 쓴다 |

## Claude Code 플러그인

플러그인은 에이전트가 Bash 도구로 맨 `xcodebuild`, `tuist`, `gradlew`, `emulator`, `simctl boot`를 실행하려 하면 막고, `maitred seat`로 감싼 명령을 알려 준다. `/maitred:setup` 스킬은 `maitred setup`을 `--dry-run`으로 먼저 보여 준 뒤 config에 쓴다. maitred CLI가 PATH에 있어야 한다.

```sh
claude plugin install maitred --marketplace juyeong525/maitred
```

판정 규칙, 막는 명령과 작업의 표, maitred가 없을 때의 동작은 [docs/hook.md](docs/hook.md)에 있다.

## 개발

Rust stable과 clippy, rustfmt가 필요하다. Homebrew로 설치하려면 아래 순서를 따른다.

1. `brew install rustup`을 실행한다.
2. `$(brew --prefix rustup)/bin`을 `PATH`에 추가한다. Homebrew의 rustup은 기본 `PATH`에 연결되지 않는다.
3. `rustup default stable`을 실행한다.

macOS CI는 PR마다 아래 네 명령을 돌린다. PR을 올리기 전에 로컬에서 같은 순서로 돌린다.

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo build --locked
cargo test --locked
```
