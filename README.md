# maitred
> **maitred** = 식당 지배인(maître d'). 맥에 자리(메모리)가 있을 때만 빌드를 들여보내고, 오래 앉아 있는 손님(시뮬레이터·에뮬레이터·Metro 등)은 안 쓰면 비켜 주게 하는, 로컬 맥 전체에 하나뿐인 메모리 인식 큐.

Seats your builds when your Mac has room — a local, memory-aware queue for parallel worktree agents (iOS · Android · cross-platform)

- 제품 요구사항: [docs/PRD.md](docs/PRD.md)

## 개발

Rust stable(clippy·rustfmt 포함)이 필요하다. Homebrew라면 `brew install rustup`, `$(brew --prefix rustup)/bin`을 `PATH`에 추가, `rustup default stable` 순서로 설치한다.

PR마다 macOS CI가 아래 네 단계를 돌린다. 올리기 전에 로컬에서도 같은 순서로 확인한다.

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo build --locked
cargo test --locked
```
