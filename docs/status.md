# status가 보여 주는 것

> 이슈 #6, #8 · 숫자를 정하는 규칙은 [seat 설계](seat.md)에 있다.

`maitred status`는 이 맥의 예산, 앉은 작업, 대기 작업, 남은 데몬, maitred가 켜 둔 시뮬레이터와 에뮬레이터, 현재 폴더 프로젝트의 작업 비용을 보여 준다. `--json`을 붙이면 같은 내용을 에이전트가 읽을 JSON 한 줄로 낸다. `maitred queue`는 status의 대기 구역만 보여 준다.

## 숫자는 seat의 입장 판정에서 나온다

status는 숫자를 따로 계산하지 않고 seat가 입장을 판정하는 함수를 그대로 부른다. 그래서 status가 보이는 숫자와 seat가 내린 판정이 어긋나지 않는다.

- 예산은 seat와 같은 `config`에서 `전체 메모리 - usual_apps - headroom`으로 구한다.
- 사용량은 seat의 사용량 함수로 구한다. 프로젝트·작업마다 앉은 작업의 예약 합, 남은 데몬의 지금 footprint 합, 시뮬레이터와 에뮬레이터의 메모리 합 중 가장 큰 것을 더한다.
- 대기자마다 seat의 입장 판정 함수를 다시 불러, 그 대기자가 지금 판정을 받으면 seat가 낼 대기 이유를 그대로 보인다. 대기자가 stderr에 낸 `대기 — ` 뒤의 문구와 같다.
- 작업 비용은 seat와 같은 규칙으로 기본값과 이 맥·프로젝트에 기록된 값 중 큰 쪽이다.

압력은 seat와 같이 macOS의 압력 수준을 읽는다. 테스트에서는 `MAITRED_PRESSURE`를 따른다([seat 설계](seat.md#테스트용-환경-변수)).

## status는 상태 폴더를 바꾸지 않는다

status와 queue는 상태 폴더의 어떤 파일도 만들거나 고치거나 지우지 않는다.

- `lock` 파일이 있으면 읽기 전용으로 열고, `seats/`, `daemons/`, `costs`를 읽는 동안만 공유 flock을 쥔다. 출력은 락을 푼 뒤에 쓴다.
- `lock` 파일이 없으면 락 없이 읽는다. 이 맥에서 seat가 한 번도 돌지 않은 상태라 읽을 기록이 없다. 폴더와 `lock` 파일은 만들지 않는다.
- 유휴 기준 시간이 지난 시뮬레이터와 에뮬레이터도 끄지 않는다. 다음 seat나 `clean --delete`가 끈다([빌려 쓰기](borrow.md#유휴-정리는-seat와-clean이-한다)).
- 죽은 기록과 읽을 수 없는 기록은 지우지 않고 `회수할 기록`으로 보인다. 다음 seat가 판정 구간에서 지운다. 사용량과 앉은 작업 목록에는 넣지 않는다. seat도 이 기록을 지운 뒤 판정하기 때문이다.

공유 flock을 쓰는 이유는 seat가 판정할 때 보는 것과 같은 한 시점을 보기 위해서다. seat는 기록을 배타 flock 아래에서만 바꾼다. 락 없이 파일을 하나씩 읽으면, 읽는 사이에 앉은 seat 하나가 나가고 대기자 하나가 들어온 경우 둘을 모두 앉은 작업으로 볼 수 있다. 그러면 어떤 seat도 내린 적 없는 예산 초과를 보인다. 공유 flock끼리는 서로 막지 않는다. seat는 status가 파일 몇 개를 읽는 동안만 기다린다.

## 사람용 출력

```
예산 14.0G = 메모리 24.0G - 평소 앱 8.0G - 여유 2.0G
사용 9.1G, 남음 4.9G, 압력 normal
앉은 작업 1개
  ios-build  4.0G  3분  pid 812  maitred  기기 R5CT1234567
대기 2개
  1  gradle-build  10.0G  40초  pid 955  maitred  예산 부족 (사용 중 9.1G + 이 작업 10.0G > 예산 14.0G)
  2  ios-build  4.0G  12초  pid 990  other-app  앞에 1개
남은 데몬 1개
  java  1.1G  pid 777  gradle-build  other-app
켜 둔 기기 1개
  시뮬레이터  11111111-2222-4333-8444-555555555555  4.0G  ios-sim  maitred  유휴 12분, 18분 뒤 끔
비용 (maitred)
  android-emu  4.0G  기록 없음
  gradle-build  10.0G  기록 9.6G, 3일 전
  ios-build  4.0G  기록 3.9G, 2일 전
  ios-sim  4.0G  기록 없음
```

| 구역 | 내용 |
| --- | --- |
| 첫 두 줄 | 예산과 그 입력, 사용량, 남은 예산, 압력이다. 남은 예산은 0 아래로 내려가지 않는다. 앉은 작업이 없을 때 맨 앞 대기자는 예산을 넘어도 들어가므로, 사용량이 예산보다 클 수 있다 |
| 앉은 작업 | 작업, 예약한 메모리, seat가 시작한 뒤 지난 시간, seat의 pid, 프로젝트 이름, 잡은 실기기다. 없으면 `앉은 작업 없음` |
| 대기 | 번호표 순서다. 작업, 비용, 실기기, 지난 시간, pid, 프로젝트 이름, 대기 이유를 보인다. 다음 판정에서 들어갈 대기자는 `곧 들어감`이다. 없으면 `대기 없음` |
| 남은 데몬 | seat가 끝날 때 남아 아직 살아 있는 프로세스다. 이름, 지금 footprint, pid, 그 seat의 작업과 프로젝트 이름이다. 없으면 구역을 뺀다 |
| 켜 둔 기기 | maitred가 켰고 지금 아무 seat도 쥐지 않은 시뮬레이터와 에뮬레이터다. 종류, ID, 예산에 센 메모리, 켠 seat의 작업과 프로젝트 이름, 언제 끌지를 보인다. 끄기에 실패한 적이 있으면 `(끄기 N번 실패)`가 붙는다. 세 번 끄지 못한 기기는 `관리 중단, 켜져 있음`이고, 정리가 꺼진 것을 볼 때까지 이 구역에 남아 예산에 든다. 끄던 정리가 죽었으면 남은 끄기 도구를 기다린다거나 다음 정리가 상태를 다시 본다고 보인다([빌려 쓰기](borrow.md#끄던-정리가-죽어도-표시는-남는다)). 끈 뒤 30초 안에 꺼짐을 읽지 못한 기기는 `꺼지는 중에서 멈춤, 이 기기를 기다리는 seat나 clean --delete가 다시 봄`이고, 끝에 사람이 칠 명령(`직접 끄세요: xcrun simctl shutdown <UDID>`, 에뮬레이터는 `adb -s <시리얼> emu kill`)이 붙는다. 그동안 그 기기를 기다리는 seat는 들어가지 않는다([빌려 쓰기](borrow.md#꺼짐을-읽을-때까지-표시를-지킨다)). seat가 쥔 기기는 앉은 작업 줄에 `기기 <ID>`로 보인다. 없으면 구역을 뺀다 |
| 비용 | 현재 폴더 프로젝트의 작업마다 seat가 예약할 비용과 기록된 최대 메모리, 잰 지 지난 시간이다. config에 없는 작업의 기록은 비용 칸이 `모르는 작업`이다 |
| 회수할 기록 | 상태 폴더 안 경로와 이유(`죽음` 또는 `읽을 수 없음`)다. 없으면 구역을 뺀다 |

프로젝트 이름은 프로젝트 경로의 마지막 폴더 이름이다. 경로가 `.git`으로 끝나면 그 위 폴더 이름이다. 전체 경로는 `--json`에 있다.

대기 줄의 순서는 번호표 순서다. 실기기를 기다리는 대기자는 뒤의 seat가 앞지를 수 있으므로([seat 설계](seat.md#실기기를-기다리는-대기자는-앞지를-수-있다)), 실제로 들어가는 순서는 대기 이유를 함께 봐야 안다.

## JSON 출력

`maitred status --json`은 JSON 객체 하나를 한 줄로 낸다. 메모리는 바이트, `since`와 `peak_at`은 유닉스 초, `age`와 `peak_age`는 지난 초다. 필드를 빼거나 이름을 바꾸지 않는다. 새 필드는 더할 수 있으므로 읽는 쪽은 모르는 필드를 무시한다.

| 필드 | 형식 | 내용 |
| --- | --- | --- |
| `total` | 수 | 이 맥의 전체 메모리 |
| `usual_apps` | 수 | config의 평소 앱 몫 |
| `headroom` | 수 | config의 여유분 |
| `budget` | 수 | 예산 |
| `used` | 수 | seat 판정과 같은 규칙으로 센 사용량 |
| `free` | 수 | `budget - used`. 0 아래로 내려가지 않는다 |
| `pressure` | 문자열 | `normal`, `warning`, `critical` 중 하나 |
| `seated` | 배열 | 앉은 작업. 항목은 아래 seat 객체 |
| `waiting` | 배열 | 대기 작업, 번호표 순서. 항목은 seat 객체에 `position`, `blocked_by`, `reason`을 더한 것 |
| `daemons` | 배열 | 남은 데몬. `pid`, `name`, `project`, `task`, `footprint` |
| `devices` | 배열 | 앉은 seat가 쥔 기기와 maitred가 켜 둔 기기. 항목은 아래 기기 객체 |
| `costs` | 객체 | `machine`, `project`, `tasks` |
| `stale` | 배열 | 회수할 기록. `path`, `reason` |

seat 객체의 필드는 아래와 같다.

| 필드 | 형식 | 내용 |
| --- | --- | --- |
| `task` | 문자열 | 작업 |
| `project` | 문자열 | 프로젝트 경로(git 공통 폴더) |
| `dir` | 문자열 | seat를 실행한 폴더 |
| `cmd` | 문자열 | 실행할 명령 |
| `device` | 문자열 또는 null | `--device`로 잡은 실기기 ID |
| `memory` | 수 | 예약한 메모리 |
| `pid` | 수 | seat 프로세스의 pid |
| `since` | 수 | seat가 시작한 시각 |
| `age` | 수 | seat가 시작한 뒤 지난 초 |

`waiting` 항목에만 있는 필드는 아래와 같다.

| 필드 | 형식 | 내용 |
| --- | --- | --- |
| `position` | 수 | 줄에서의 순서. 1부터 센다 |
| `blocked_by` | 문자열 또는 null | `ahead`(앞 대기자), `device`(기기를 다른 seat가 쓰거나 정리가 끄는 중), `pressure`(압력), `budget`(예산) 중 하나. 다음 판정에서 들어가면 null |
| `reason` | 문자열 또는 null | 사람용 대기 이유. seat가 stderr에 내는 문구와 같다 |

기기 객체의 필드는 아래와 같다. `pid`가 null인 항목은 maitred가 켜 두었고 지금 아무 seat도 쥐지 않은 기기다. 사람용 출력의 `켜 둔 기기` 구역과 같다.

| 필드 | 형식 | 내용 |
| --- | --- | --- |
| `type` | 문자열 | `physical`, `simulator`, `emulator` 중 하나 |
| `id` | 문자열 | 실기기는 UDID나 adb 시리얼, 시뮬레이터는 UDID, 에뮬레이터는 AVD 이름 |
| `task` | 문자열 | 쥔 seat의 작업. 아무도 쥐지 않았으면 그 기기를 켠 seat의 작업 |
| `pid` | 수 또는 null | 쥔 seat의 pid. 아무도 쥐지 않았으면 null |
| `memory` | 수 | 예산에 센 기기 메모리. 실기기는 0 |
| `managed` | 참/거짓 | maitred가 켠 기기라서 끌 수 있거나, 끄는 중이거나, 꺼지기를 기다리면 참. 세 번 끄지 못해 관리를 멈췄고 `closing`이 거짓인 기기는 거짓이다 |
| `closing` | 참/거짓 | maitred가 끄는 중이거나 꺼진 것을 아직 읽지 못한 기기면 참. 그동안 그 기기를 `--device`로 달라는 seat는 기다린다. 쥔 seat가 있으면 거짓이다 |
| `idle` | 수 또는 null | 아무도 쥐지 않은 뒤 지난 초. 쥔 seat가 있으면 null |
| `tries` | 수 | 끄기를 시도했지만 끄지 못한 횟수. 정리가 끄는 중이거나 꺼짐을 기다리는 중이면 지금 시도를 포함한다. 3번 실패하면 maitred는 그 기기를 더 끄지 않는다 |

`pid`가 null이고 `managed`가 거짓인 항목은 세 번 끄지 못해 관리를 멈췄지만 아직 켜져 있는 기기다. 사람용 출력의 `관리 중단, 켜져 있음`과 같다. 정리가 꺼진 것을 볼 때까지 `used`에 든다. 관리를 멈춘 기기라도 `closing`이 참이면 `managed`도 참이다. maitred가 그 기기를 달라는 seat를 아직 막고 있기 때문이다.

`costs.machine`은 비용표가 이 맥을 가리키는 값(코어 수와 메모리 크기)이고, `costs.project`는 status를 실행한 폴더의 프로젝트 경로다. `costs.tasks` 항목은 `task`, `cost`, `default`, `peak`, `peak_at`, `peak_age`다. `cost`는 seat가 이 프로젝트에서 그 작업에 예약할 메모리다. config에 없는 작업이면 `cost`와 `default`가 null이다. 기록이 없으면 `peak`, `peak_at`, `peak_age`가 null이다.

`stale` 항목의 `path`는 상태 폴더 안 경로(예: `seats/1234`)이고, `reason`은 `dead` 또는 `unreadable`이다.

```json
{"total":25769803776,"usual_apps":8589934592,"headroom":2147483648,"budget":15032385536,"used":8658403616,"free":6373981920,"pressure":"normal","seated":[{"task":"ios-build","project":"/Users/me/src/maitred/.git","dir":"/Users/me/src/maitred","cmd":"/bin/sleep 40","device":"R5CT1234567","memory":4294967296,"pid":40729,"since":1796619722,"age":3}],"waiting":[{"task":"gradle-build","project":"/Users/me/src/maitred/.git","dir":"/Users/me/src/maitred","cmd":"/usr/bin/true","device":null,"memory":10737418240,"pid":40760,"since":1796619723,"age":2,"position":1,"blocked_by":"budget","reason":"예산 부족 (사용 중 8.1G + 이 작업 10.0G > 예산 14.0G)"}],"daemons":[{"pid":40722,"name":"dd","project":"/Users/me/src/maitred/.git","task":"android-emu","footprint":68469024}],"devices":[{"type":"physical","id":"R5CT1234567","task":"ios-build","pid":40729,"memory":0,"managed":false,"closing":false,"idle":null,"tries":0},{"type":"simulator","id":"11111111-2222-4333-8444-555555555555","task":"ios-sim","pid":null,"memory":4294967296,"managed":true,"closing":false,"idle":720,"tries":0}],"costs":{"machine":"15 cores, 24.0G","project":"/Users/me/src/maitred/.git","tasks":[{"task":"android-emu","cost":4294967296,"default":4294967296,"peak":73713104,"peak_at":1796619722,"peak_age":3},{"task":"gradle-build","cost":10737418240,"default":10737418240,"peak":null,"peak_at":null,"peak_age":null}]},"stale":[]}
```

## 오류

status는 seat와 같은 `config`와 `costs`를 읽는다. 둘 중 하나가 형식에 맞지 않으면 파일과 줄 번호를 보이고 exit 1로 끝난다. 그 상태에서는 seat도 같은 이유로 실패하므로, 다른 숫자를 보이지 않는다. queue는 `costs`를 읽지 않지만 `config`가 깨지면 같은 방식으로 실패한다.
