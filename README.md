# maitred
> **maitred** = 식당 지배인(maître d'). 맥에 자리(메모리)가 있을 때만 빌드를 들여보내고, 오래 앉아 있는 손님(시뮬레이터·에뮬레이터·Metro 등)은 안 쓰면 비켜 주게 하는, 로컬 맥 전체에 하나뿐인 메모리 인식 큐.

Seats your builds when your Mac has room — a local, memory-aware queue for parallel worktree agents (iOS · Android · cross-platform)

- 제품 요구사항: [docs/PRD.md](docs/PRD.md)
- 메모리 숫자 실측 보고서: [docs/memory-measurement.md](docs/memory-measurement.md)
- `seat`가 자리를 정하는 방법과 설정: [docs/seat.md](docs/seat.md)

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
