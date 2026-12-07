# 메모리 숫자 실측 보고서

> 이슈 #2 · 측정일 2026-12-04, 2026-12-05 · 도구는 숨은 개발용 명령 `maitred measure`와 `scripts/measure-build.sh`
> 이 문서의 GB는 10⁹바이트다. **(추정)** 은 직접 대조하지 않은 내용이다.
> 빌드와 압력 수치는 맥 한 대에서 잰 값이다. 12-04에 4회, 12-05에 최종 코드로 3회 쟀다. 원자료(trace, top 기록)는 저장소에 남기지 않았으므로 같은 값을 다시 낼 수 없다. 확인하려면 같은 절차로 새로 잰다.

maitred는 전체 메모리, 메모리 압력, 스왑, 그리고 명령 하나와 그 하위 프로세스 전체의 최대 메모리를 보고 빌드를 들여보낸다.
이 문서는 그 숫자가 무엇을 재는지, 실제 iOS 빌드와 Gradle 빌드에서 어떤 값이 나왔는지, PRD 6.4의 두 가정이 맞는지를 적는다.

## 결론

- **명령 트리의 최대 메모리는 한 샘플 간격(100ms)보다 오래 산 프로세스만 센다.** 값은 그 프로세스들의 phys_footprint 합이다. 알려진 크기의 고정물을 정확히 재고, 같은 프로세스를 `footprint`와 바이트 단위까지 같게 잰다. 간격보다 짧게 산 프로세스는 `peak`에도 `peak_lifetime_max`에도 없다. 이번 빌드에서 `peak_lifetime_max`는 `peak`보다 0.9~11.5% 컸지만, 이 차이가 놓친 양의 상한은 아니다.
- **이 맥에서 빌드 하나의 비용**은 다음과 같다. 어느 쪽이든 RSS로 재면 틀린다.
  - iOS 빌드는 3.1~3.9GB다. 세 번 쟀다.
  - Gradle 빌드는 새 데몬일 때 9.2~9.5GB다. 두 번 쟀다.
- **메모리 압력 수준은 입장 판단의 주 신호로 쓰기에 늦다.** 12-04에는 압축 메모리가 9.4GB까지 차고 가용 비율이 38%까지 떨어지는 동안 789번 읽어 모두 normal이었다. 12-05에는 Gradle 빌드 중 warning으로 바뀌었지만, 그때 압축 메모리는 이미 10.2GB였고 warning 동안 스왑이 1.8GB 늘었다. 차단 조건으로만 쓰고, 입장의 주 조건은 실측 비용의 합으로 둔다.
- **빌드 밖에서 재사용되는 데몬은 트리 측정에 안 잡힌다.** 데몬을 재사용한 Gradle 빌드의 트리는 0.11GB였고, 같은 시각 데몬은 9.85GB를 쓰고 있었다. seat는 남아 있는 데몬을 따로 세어 사용 중 비용에 더해야 한다.

## 이 측정으로 정할 것

측정 전에 두 가지를 정하려고 했다.

1. seat의 입장 조건에 압력 수준만 쓸지, 가용 비율이나 비용 합을 같이 쓸지.
2. `gradle-build` 비용에 Gradle·Kotlin 데몬을 넣을지, 넣는다면 어떻게 셀지.

## 숫자마다 무엇을 재나

`maitred measure`는 아래 값을 `key=value`로 출력한다. 시스템 값은 `src/memory/darwin.rs`에서 읽는다.

| 값 | 출처 | 뜻 | 다른 도구와의 관계 |
| --- | --- | --- | --- |
| `total_bytes` | `sysctl hw.memsize` | 물리 메모리 크기 | 활동 모니터의 "물리적 메모리"와 같다 (추정) |
| `used_bytes` | `host_statistics64`. (anonymous − purgeable + wired + compressor 점유) × 16KB | 앱이 쓰는 메모리, 커널이 묶어 둔 메모리, 압축기가 차지한 메모리의 합 | vm_stat 값으로 다시 계산하면 같다 (측정). 활동 모니터의 "사용된 메모리"에 대응한다 (추정). `top`의 PhysMem "used"는 더 크다. 같은 시각에 13.5GB 대 17GB, 15.5GB 대 21GB였다 (측정). 파일 캐시를 넣기 때문이다 (추정) |
| `compressed_bytes` | compressor 점유 페이지 × 16KB | 압축된 데이터가 차지한 물리 메모리. 압축 전 크기가 아니다 | vm_stat의 "Pages occupied by compressor"와 같다 (측정) |
| `swap_used_bytes`, `swap_total_bytes` | `sysctl vm.swapusage` | 스왑 파일 사용량과 지금까지 만든 스왑 파일 크기의 합 | `swap_total`은 고정값이 아니다. 측정 중에 macOS가 9.2GB에서 11.2GB로 늘렸다 (측정) |
| `pressure` | `sysctl kern.memorystatus_vm_pressure_level`의 1, 2, 4 | 커널의 압력 단계 normal, warning, critical | SDK의 `DISPATCH_MEMORYPRESSURE_*`와 같은 값이다. xnu는 내부 단계 Urgent도 warning으로 내보낸다 (xnu `kern_memorystatus_notify.c`) |
| `available_percent` | `sysctl kern.memorystatus_level` | 커널이 가용으로 보는 페이지의 비율 | `memory_pressure`의 "System-wide memory free percentage"와 같다 (측정) |
| `peak_footprint_bytes` | 트리 멤버마다 `proc_pid_rusage`의 `ri_phys_footprint`를 더한 값의 최대 | 명령과 하위 프로세스 전체가 동시에 요구한 메모리 | 프로세스 하나의 값은 `top`의 MEM, `footprint -p`의 phys_footprint와 같다 (측정). 활동 모니터의 프로세스별 "메모리"와 같은 값이다 (추정) |
| `peak_lifetime_max_bytes` | 같은 샘플에서 `ri_lifetime_max_phys_footprint`를 더한 값의 최대 | 그 샘플에 살아 있던 멤버마다 지금까지의 최대 footprint를 더한 값 | 상한이 아니다. 두 샘플 사이에 태어나고 끝난 프로세스는 `peak_footprint_bytes`처럼 이 값에서도 빠진다. 멤버마다 최대치에 이른 시각이 다르면 실제 최대보다 클 수도 있다 |
| trace의 `resident` | `ri_resident_size`의 합 | RSS. 지금 물리 메모리에 올라와 있는 페이지 | `ps`의 RSS와 같은 개념이다 |

phys_footprint는 xnu `osfmk/kern/task.c`의 정의대로 internal, internal_compressed, iokit_mapped, purgeable_nonvolatile, page_table 등을 더한 값이다. 압축된 익명 메모리를 압축 전 크기로 포함하므로 압축이 일어나도 줄지 않는다. 공유된 깨끗한 파일 페이지는 넣지 않는다. 스왑으로 나간 페이지도 계속 들어 있다고 보는데, 소스에서 확인하지 못해 (추정)이다.

RSS는 메모리 요구량을 재는 데 쓸 수 없다. 이번 측정에서 두 방향으로 틀렸다.

- iOS 빌드에서 RSS 합은 footprint 합의 1.7~1.9배였다. 컴파일러 15개가 같은 공유 라이브러리와 매핑 파일을 각자 센다.
- Gradle 빌드에서 RSS 합은 footprint 합의 0.6~0.8배였다. 시스템이 JVM 힙을 압축하자 RSS만 줄었다. 남은 Kotlin 데몬 하나는 footprint 2.56GB, RSS 1.03GB였다.

## 명령 트리를 재는 방법

`memory::spawn`이 명령을 띄우고, `Running::wait`가 기본 100ms마다 트리를 샘플링한다. #3 seat도 이 두 함수를 쓴다.

1. 명령을 자기 프로세스 그룹에서 띄운다(`process_group(0)`). 처음 멤버는 띄운 자식 하나다.
2. 샘플마다 두 방법으로 새 멤버를 찾는다.
	- 명령의 프로세스 그룹을 `proc_listpgrppids`로 훑는다. 부모가 두 샘플 사이에 끝나 launchd 밑으로 옮겨진 자손도 그룹에는 남아 있어서 여기서 잡힌다.
	- 살아 있는 멤버마다 자식을 `proc_listchildpids`로 찾는다. Gradle 데몬처럼 setsid로 그룹을 떠나는 프로세스는 부모가 살아 있는 동안 여기서 잡힌다.
3. 한 번 멤버가 된 프로세스는 부모가 끝나도 빠지지 않는다. 그래서 빌드 중에 뜬 데몬은 두 방법 중 하나로 한 번 보이면 끝까지 멤버다.
4. pid 재사용은 시작 시각(`ri_proc_start_abstime`)으로 막는다. 종료 후 회수되지 않은 좀비는 사라진 것으로 친다.
5. 명령이 끝난 직후 한 번 더 샘플링한다. 그때 살아 있는 멤버가 `leftover`다.

명령은 터미널의 포그라운드 그룹 밖에서 돈다. 그래서 터미널이 보내는 시그널은 maitred가 받는다. maitred는 INT, QUIT, HUP, TERM을 받으면 명령 그룹에 같은 시그널을 보내고 이어서 SIGCONT를 보낸다. SIGCONT는 터미널을 읽다 멈춘 명령도 시그널을 처리하게 한다. 그 뒤 명령이 끝나기를 기다려 평소처럼 요약과 trace를 남긴다. 처음 넘긴 시각부터 10초가 지나도 명령이 끝나지 않으면 그룹에 SIGKILL을 보낸다(#3). 시작할 때 무시 상태였던 시그널은 계속 무시한다. 예를 들어 `nohup` 아래의 HUP가 그렇다.

종료 코드는 명령의 것이다. 명령이 시그널로 끝났으면 128+번호다. 명령을 띄우지 못하면 셸 관례대로 없는 명령은 127, 실행할 수 없는 경로는 126이다. trace 쓰기나 시스템 값 읽기가 실패하면 stderr에 한 번 경고하고 계속 잰다.

알려진 한계는 다섯 가지다.

- **명령 전부터 있던 프로세스.** 재사용된 Gradle·Kotlin 데몬과 `ibtoold`는 트리에 들어오지 않는다. 아래 데몬 절에서 크기를 잰다.
- **launchd나 XPC가 띄운 도우미.** 예를 들어 `simdiskimaged`는 iOS 빌드 동안 382MB에서 395MB로 커졌지만 트리 밖이다. 이번 빌드에서는 13MB로 작았다.
- **한 샘플 간격보다 짧게 산 프로세스.** `peak_footprint_bytes`와 `peak_lifetime_max_bytes` 모두에서 빠진다. `--interval-ms 500`에서 0.1초 뒤에 떠서 곧 끝난 256MB `dd`는 두 값 어디에도 없었다. 100ms 간격에서 이런 프로세스가 얼마나 되는지는 재지 못했다.
- **그룹을 떠나고 부모도 한 간격 안에 끝나는 프로세스.** setsid한 뒤 다시 fork하고 끝나는 이중 fork 데몬이 여기에 해당한다.
- **터미널 작업 제어.** 명령은 터미널의 백그라운드 그룹에 있다. 그래서 명령이 터미널을 읽으면 SIGTTIN으로 멈춘다. 이때도 Ctrl-C로 끝낼 수 있다. Ctrl-Z는 maitred만 멈추고 명령은 계속 돈다.

## 측정 환경

- 맥은 M5 Pro 15코어, 24GB, 페이지 16KB이고 macOS 27.2와 Xcode 27.2를 쓴다.
- 같은 맥에서 다른 에이전트들이 일하고 있었다. 12-04 측정 전 스왑은 11.2GB 중 10.9GB, 12-05에는 8.1GB가 차 있었다. 실행마다 다른 `xcodebuild`, Gradle, `swift-frontend`가 없는지 확인한 뒤 시작했고, 무거운 빌드는 한 번에 하나만 돌렸다.
- 대상 프로젝트는 APFS 복제(`cp -c`)로 임시 경로에 복사했다. 새 경로에는 기본 위치에 새 DerivedData가 생긴다. 그래서 첫 빌드는 새 워크트리의 첫 빌드처럼 콜드 빌드다. `-derivedDataPath`는 쓰지 않았다. 측정 뒤에 복사본과 그 DerivedData를 지웠다.
- 12-04 수치(I1, I2, G1, G2)는 그룹 훑기(위 2단계의 첫 방법)를 넣기 전의 maitred로 쟀다. 그래서 12-05에 최종 코드(`0739600`)로 I3, G3, G4를 다시 쟀다. 결과는 같은 범위에 있었다. iOS는 `ibtoold`를 빼면 3.47GB로 I1과 I2 사이였고, Gradle은 9.46GB에서 9.23GB로 2% 달랐다.
- 모든 실행은 `scripts/measure-build.sh`로 돌렸다. 이 스크립트는 `maitred measure --trace`와 `/usr/bin/time -l`로 빌드를 감싸고, 5초마다 `top`을 기록한다.

## iOS 빌드

대상은 iOS 앱(SwiftUI)이다. Tuist로 생성한 프로젝트 33개에 타깃 123개가 있고, SPM 패키지는 34개다. 외부 SDK 14개는 미리 구운 xcframework로 들어간다. 개발용 앱 스킴을 꺼진 시뮬레이터 destination으로 빌드했다. 시뮬레이터는 부팅되지 않았다.

| 실행 | 소요 | 작업량 | peak | peak 때 구성 | peak_lifetime_max | 500ms로 솎기 | RSS 합 최대 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| I1 첫 빌드 | 33.9초 | SwiftCompile 2011, CompileC 404, 프로세스 1201 | 3.55GB (10.6초) | swift-frontend 15개 2.52GB, SWBBuildService 0.69GB, xcodebuild 0.20GB | 3.64GB (+2.6%) | 3.36GB (−5.1%) | 6.01GB |
| I2 `clean build` | 33.6초 | 같음, 프로세스 1200 | 3.14GB (12.9초) | swift-frontend 15개 2.19GB, SWBBuildService 0.44GB, xcodebuild 0.20GB | 3.41GB (+8.6%) | 2.93GB (−6.7%) | 5.99GB |
| I3 첫 빌드, 최종 코드 | 34.2초 | 같음, 프로세스 1227 | 3.88GB (15.1초) | swift-frontend 14개 2.32GB, SWBBuildService 0.79GB, ibtoold 7개 0.41GB, xcodebuild 0.20GB | 4.33GB (+11.5%) | 3.88GB (0%) | 6.59GB |

세 번 모두 `BUILD SUCCEEDED`였고, 실행 중 압력은 normal, 가용 비율은 47% 이상이었다. 스왑은 변하지 않았다. 압축 메모리는 12-04에는 변하지 않았고, I3 동안에는 5.9GB에서 8.6GB로 늘었다.

peak을 정하는 것은 동시에 도는 `swift-frontend` 수다. peak 순간에 14~15개가 돌았는데, 이 수는 코어 수(15)와 같거나 하나 적다. 그래서 이 맥과 이 프로젝트에서 iOS 빌드 하나는 3.1~3.9GB에서 멈춘다. 코어가 더 많은 맥이면 peak도 더 클 것이다 (추정). 세 실행의 최대와 최소는 24% 달랐다. 그 가운데 0.41GB는 I3에서만 트리 안에 있던 `ibtoold`다.

빌드는 에셋 카탈로그를 컴파일하려고 `ibtoold`를 띄우고, 이 프로세스는 빌드가 끝나도 남는다. I2 뒤에 `ibtoold` 3개가 각각 59MB로 남았다. I1의 트리에는 `ibtoold`가 없었는데, 같은 컴파일 단계가 11번 있었다. 그래서 I1은 앞선 실행이 남긴 `ibtoold`를 재사용했다고 본다 (추정). I3 전에는 살아 있는 `ibtoold`가 없었고, I3에서는 7개가 트리 안에서 떠서 끝까지 남았다. 이것도 재사용 가설과 맞는다. 측정 뒤 남은 `ibtoold`는 모두 껐다.

## Gradle 빌드와 데몬

대상은 Android 앱이다. 저장소는 183개 모듈이고 Gradle 9.3.1, AGP 9.1.1, Kotlin 2.3.20을 쓴다. `./gradlew clean :<앱>:app:assembleDevDebug --no-build-cache`를 날마다 두 번 돌렸다. 매번 첫 실행 전에는 Gradle 데몬이 0개였다. 데몬은 프로젝트 설정대로 JDK 21과 `-Xmx6g`로 떴다.

| 실행 | 소요 | 작업량 | 트리 peak | peak 때 구성 | peak_lifetime_max | 빌드 뒤 남은 프로세스 |
| --- | --- | --- | --- | --- | --- | --- |
| G1 새 데몬 | 69.9초 | 태스크 1515개 실행 | 9.46GB (69.4초) | java 4개 9.35GB, aapt2 9개 0.11GB | 9.58GB (+1.3%) | GradleDaemon 5.99GB, KotlinCompileDaemon 2.56GB와 0.66GB, 합 9.20GB |
| G2 데몬 재사용 | 24.7초 | 태스크 1579개 실행 | 0.11GB | gradlew 클라이언트 java 1개 | 0.11GB | 없음 |
| G3 새 데몬, 최종 코드 | 55.9초 | 태스크 1515개 실행 | 9.23GB (55.4초) | java 4개 9.17GB, aapt2 1개 0.06GB | 9.32GB (+0.9%) | GradleDaemon 5.59GB, KotlinCompileDaemon 2.76GB와 0.68GB, 합 9.03GB |
| G4 데몬 재사용, 최종 코드 | 35.1초 | 태스크 1579개 실행 | 0.11GB | gradlew 클라이언트 java 1개 | 0.11GB | 없음 |

네 번 모두 `BUILD SUCCESSFUL`이었다. 12-04의 G1과 G2 동안 압력은 내내 normal이었다. G3에서는 34.8초에 warning으로 바뀌었고 G4 내내 warning이었다. 아래 압력 절에서 다룬다.

G1의 트리 footprint는 10초 단위로 1.2, 3.8, 5.9, 6.3, 7.8, 9.0, 9.5GB였다. JVM은 힙을 돌려주지 않기 때문에 peak은 빌드가 끝나기 직전에 나오고, 빌드가 끝나도 그 크기 그대로 남는다. 이 빌드 동안 시스템 압축 메모리는 2.7GB에서 7.3GB로 늘었고 가용 비율은 72%에서 52%로 떨어졌다. G3도 같은 모양이었다. 10초 단위로 1.4, 3.4, 6.1, 8.9, 9.1, 9.2GB였다.

G2의 트리는 클라이언트 0.11GB만 쟀다. 빌드 일은 트리 밖에 있는 G1의 데몬이 했다. 데몬 3개의 footprint는 G2 전 9.20GB에서 G2 직후 9.85GB가 됐다(`footprint -p`). G4에서도 9.03GB에서 9.81GB가 됐다. 이 빌드의 실제 메모리 사용에서 트리가 센 몫은 1%다.

남은 데몬은 이렇게 센다.

- **빌드가 새로 띄운 데몬.** 트리 멤버십이 유지되므로 `leftover` 줄로 나온다. 줄 수가 데몬 수이고, 바이트가 그 순간의 footprint다. G1은 3개, 9.20GB였고, G3은 3개, 9.03GB였다.
- **빌드 전부터 있던 데몬.** 트리에 안 들어온다. 실행 전후의 `pgrep -fl 'GradleDaemon|KotlinCompileDaemon'` 목록과 `top` 기록으로 센다. seat는 자기가 띄운 실행의 `leftover` pid를 기억해 두고, 그 pid가 살아 있는 동안 footprint를 다시 읽으면 된다.

측정 뒤 G1과 G3이 띄운 데몬은 pid로 SIGTERM을 보내 껐다. `./gradlew --stop`은 다른 에이전트가 쓰는 같은 버전 데몬까지 끄므로 쓰지 않았다.

## 다른 도구와 비교

| 도구 | 재는 것 | I1 | G1 | 트리 peak과 다른 이유 |
| --- | --- | --- | --- | --- |
| `/usr/bin/time -l`의 peak memory footprint | 직접 띄운 자식 하나의 평생 최대 footprint | 0.25GB | 0.13GB | `xcodebuild`나 gradlew 클라이언트만 재고 자손을 빼먹는다 |
| `/usr/bin/time -l`의 maximum resident set size | 기다린 자손 중 가장 큰 하나의 최대 RSS | 2.46GB | 0.15GB | 합이 아니라 하나다. 고아가 된 데몬은 기다리지 않으므로 빠진다 |
| RSS 합(trace의 `resident`) | 상주 페이지. 공유 페이지를 프로세스마다 센다 | 6.01GB | 7.58GB | iOS는 공유 페이지 중복으로 크고, Gradle은 힙 압축으로 작다 |
| `top`의 MEM | phys_footprint | 같음 | 같음 | 같은 pid를 MiB 단위로 반올림해 보여 준다 |
| `footprint -p` | phys_footprint | 같음 | 같음 | 같은 pid에서 바이트까지 같거나, 몇 초 늦게 재서 0.02% 이내로 다르다 |

`dd bs=64m` 두 개를 띄우는 고정물로도 같은 차이를 봤다. 트리 peak은 140.9MB였다. 같은 명령을 `/usr/bin/time -l`로 재면 peak footprint 1.6MB(루트 `sh`), 최대 RSS 68MB(`dd` 하나)가 나온다.

측정 비용은 작다. 34초짜리 iOS 빌드를 재는 동안 maitred가 쓴 CPU는 그룹 훑기 전 코드로 101ms, 최종 코드로 149ms였다.

## PRD 6.4 가정 판정

### 압력 신호 가정은 일부만 맞다

읽는 비용은 문제가 아니다. sysctl 한 번이면 되고, 100ms 샘플링도 빌드 시간의 0.5% 이하의 CPU만 쓴다.

문제는 신호가 늦게 바뀐다는 것이다. 12-04에는 14분 동안 압력 수준을 약 1초 간격으로 789번 읽었고 모두 normal이었다. 같은 시간에 아래 일이 있었다.

- 압축 메모리가 1.9GB에서 9.4GB 사이를 오갔다.
- 다른 에이전트의 빌드 중 약 30초 사이에 압축 메모리가 2.0GB에서 9.4GB로 늘고 가용 비율이 72%에서 39%로 떨어졌다.
- Gradle 빌드 G1 동안 압축 메모리가 4.6GB 늘었다.

12-05에는 처음으로 normal에서 warning으로 바뀌는 순간을 봤다. G3의 34.8초였고, 그때 상태는 아래와 같았다.

- 가용 비율은 41%였다. 12-04에는 38%에서도 normal이었으므로 압력 수준은 가용 비율만으로 정해지지 않는다.
- 압축 메모리는 G3 시작 때 7.6GB에서 이미 10.2GB로 늘어 있었다.
- 트리는 6.95GB를 쓰고 있었다.

warning은 G4가 끝날 때까지 이어졌다. 그동안 가용 비율은 30%까지 떨어졌고 압축 메모리는 12.4GB까지 찼다. 스왑은 G4 동안에만 8.1GB에서 9.9GB로 늘었다. critical은 한 번도 보지 못했다.

압력 수준은 압축이 이미 크게 일어난 뒤에야 바뀐다. 그래서 "하나 더 들여보내도 되나"에 답하는 주 신호로는 늦다. warning 이상이면 입장을 막는 차단 조건으로는 쓴다. warning 전이는 한 번 봤을 뿐이라, 이 시점이 스왑을 막기에 충분히 이른지는 판정할 수 없다. 이 맥에서 일부러 압력을 만들면 다른 에이전트가 느려지므로 더 재지 않았다. 이 부분은 (가정)으로 남기고 #11의 병렬 부하 측정에서 확인한다.

### 트리 측정 가정은 재사용 데몬과 짧은 프로세스를 빼면 맞다

명령이 띄운 프로세스 가운데 한 샘플 간격보다 오래 산 것은 잰다. 근거는 다음과 같다.

- 고정물 테스트의 기대값을 맞힌다. 부모가 두 샘플 사이에 끝난 고아도 들어간다.
- 같은 pid에서 `footprint`와 값이 같다.
- 이번 빌드에서 `peak_lifetime_max`는 `peak`보다 0.9~11.5% 컸다. 이 차이는 살아 있던 멤버들이 각자 최대치에 이른 시각이 샘플 시각과 달라서 생긴다. 간격보다 짧게 산 프로세스는 두 값 모두에 없으므로, 이 차이로 놓친 양의 상한을 정할 수는 없다.

빌드 중에 새로 뜬 데몬도 그룹이나 부모를 통해 한 번 보이면 멤버로 남아 `leftover`로 보인다.

잴 수 없는 것은 재사용 데몬, 한 간격보다 짧게 산 프로세스, 이중 fork 데몬이다. 이 가운데 재사용 데몬이 가장 컸다. G2에서 트리는 0.11GB였고 데몬은 9.85GB였다. Xcode의 `ibtoold`도 같은 방식으로 재사용된다.

## #3·#4에 넘기는 권고

1. seat의 입장 조건은 "(사용 중 비용 합 + 이 작업 비용 ≤ 예산) 그리고 압력 수준 normal"으로 둔다. 압력 수준은 차단 조건이다. 가용 비율이나 압축 메모리 증가를 보조 조건으로 넣을지는 #11의 병렬 측정 뒤에 정한다.
2. 사용 중 비용 합에는 실행 중인 작업의 기록 비용과 함께, 살아 있는 데몬의 지금 footprint를 더한다. seat는 자기가 띄운 실행의 `leftover` pid를 기억해 데몬을 추적한다. 다른 경로로 뜬 데몬은 프로세스 이름(`GradleDaemon`, `KotlinCompileDaemon`, `ibtoold`)으로 찾는다.
3. `gradle-build`의 비용은 데몬이 없을 때 잰 트리 peak(이 맥에서 9.2~9.5GB)으로 둔다. 데몬을 재사용한 실행의 트리 peak(0.11GB)은 비용표 보정에 쓰지 않는다. 이 값을 쓰면 비용을 1%로 잘못 줄인다.
4. #4의 보정 규칙은 보수적으로 둔다. 같은 iOS 빌드의 세 실행이 최대 24% 달랐다. 한 샘플 간격보다 짧게 산 프로세스는 어느 값에도 없으므로 실제 최대는 잰 값보다 클 수 있다. 최근 최대값처럼 높은 쪽을 따르는 규칙이 맞다 (추정).
5. JVM 데몬은 빌드가 끝나도 9GB를 쥐고 있다. 데몬 유휴 종료(PRD 2차)의 효과가 클 것으로 보인다 (추정).
6. seat를 취소할 때는 maitred에 TERM을 보낸다. maitred가 명령 그룹에 넘기고, 명령이 끝나면 요약과 비용을 남긴다. #3에서 명령이 10초 안에 끝나지 않으면 그룹에 SIGKILL을 보내도록 정했다. 그 전에는 TERM을 무시하는 명령이 끝날 때까지 maitred도 기다렸다.

부수 관찰도 하나 있다. Tuist가 생성한 `Derived/` 모듈맵에는 원래 체크아웃의 절대경로가 들어 있다. 그래서 저장소를 다른 경로에 복사하면 `tuist generate`를 다시 돌리기 전까지 모듈 재정의 오류로 빌드가 실패했다. PRD 2차의 APFS 복제 실험에서 같은 문제가 생길 수 있다.

## 다시 돌리는 법

1. release 바이너리를 만든다.

	```sh
	cargo build --release
	```

2. 시스템 값을 한 번 읽는다.

	```sh
	target/release/maitred measure
	```

3. 빌드 하나를 잰다. 결과는 첫 인자로 준 디렉터리에 `summary.txt`, `trace.csv`, `crosscheck.txt` 등으로 남는다.

	```sh
	scripts/measure-build.sh <출력 디렉터리> -- xcodebuild -workspace <작업 공간> -scheme <스킴> -destination '<시뮬레이터>' build
	scripts/measure-build.sh <출력 디렉터리> -- ./gradlew clean :<앱>:assembleDebug --no-build-cache
	```

다른 무거운 빌드가 도는 중이면 시스템 값이 섞인다. 실행 전에 `before.txt`의 "heavy processes" 칸이 비어 있는지 확인한다.
