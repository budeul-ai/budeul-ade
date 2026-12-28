<div align="center">

<img src="src/dashboard/ade.svg" alt="" width="80" height="80">

# budeul ADE

**MCP로 Claude Code 세션을 열고, 진행 상황을 확인하고, 대화를 이어 가세요.**

[다운로드](https://github.com/budeul-ai/budeul-ade/releases/latest) · [macOS](docs/desktop.md) · [Linux](docs/linux.md) · [MCP 안내](docs/protocol.md) · [English](README.md)

</div>

budeul ADE는 에이전트가 준비된 작업 공간에서 Claude Code를 제어할 수 있게 해 주는 MCP 서버입니다. 연결이 끊기면 같은 요청 ID로 원래 작업을 찾을 수 있습니다. 서버를 재시작해도 별도 감독 프로세스가 실행 중인 턴을 추적합니다.

[![오프라인 예제에서 Claude Code의 세션과 최종 답변, Rust 파일 두 개의 변경 내역을 함께 확인하는 화면](docs/images/dashboard.png)](#세션을-확인하고-이어받기)

## macOS 데스크톱 앱과 Linux 헤드리스 실행

앱에서 새로 만든 폴더에는 작업 공간 만료 시각이나 공유 MCP 토큰이 없습니다. 절전 복귀 후 리스너가 종료됐으면 설정과 실행 파일을 다시 검증하고 상태 조회로 연결을 복구합니다. 기존 운영자 설정과 외부 연결은 원래 승인 정책을 유지합니다.

[GitHub Releases](https://github.com/budeul-ai/budeul-ade/releases)에서 macOS용 Universal DMG 또는 Linux용 정적 실행 파일을 선택합니다. [빌드·배포 설정](docs/releases.md)과 [데스크톱 안내](docs/desktop.md)도 확인할 수 있습니다.

**macOS**에서는 DMG의 `budeul ADE.app`을 응용 프로그램 폴더에 복사하고 실행합니다. 브라우저를 열지 않아도 됩니다. Claude Code는 별도로 설치합니다. ⌘O로 연결 방법을 선택합니다.

⌘O의 최근 작업 공간 목록에서 이전 작업을 열 수 있습니다. 같은 작업 공간과 제어 권한이 확인되면 마지막으로 선택한 세션으로 돌아갑니다. 화면을 전환해도 에이전트는 열린 작업 공간의 MCP 주소를 계속 사용할 수 있습니다. 연필 버튼으로 별칭을 지정하거나 연결을 끊을 수 있습니다. 연결을 끊거나 앱을 종료하면 앱이 실행한 리스너가 종료됩니다. 목록에서 제거해도 프로젝트 파일과 대화 기록은 유지됩니다.

- **프로젝트 폴더 열기**는 신뢰하는 폴더를 고른 뒤 **Use Claude Code login** 또는 **Use JSON…**을 선택합니다. 기본 선택은 읽기 전용입니다. 편집 허용 시 실제 파일이 변경됩니다.
- **로컬 설정 열기**는 기존 `config.json`으로 앱에 동봉된 데몬을 실행합니다. 앱 안에서 실행 파일과 권한을 확인하세요. 설정이나 실행 파일이 바뀌면 다시 확인합니다. 편집 근거를 수집할 때는 작업 시작 전에 `evidence_files`를 지정합니다.
- **실행 중인 ADE 연결**은 같은 컴퓨터에서 `serve --ui`로 만든 비공개 `open.html`을 선택합니다. 기존 세션이 보존됩니다.

같은 위치에서 연결 파일이 교체되면 최근 작업 공간에서 [변경 내용을 확인한 뒤 다시 연결](docs/desktop.md#reconnect)하세요. 출력 폴더가 달라지면 새 `open.html`을 직접 선택합니다. 제어권이 변경되면 이전 선택과 초안은 가져오지 않습니다.

⌘N으로 **New Session**을 열고 **Workspace**에서 기존 작업 공간을 선택하거나 **Choose Folder…**로 프로젝트 경로를 지정합니다. 폴더 선택 창에서 ⇧⌘G로 경로를 입력할 수 있습니다. **Session name**은 대화 이름입니다. 기존 세션은 원래 폴더에 남습니다.

⌘K로 세션을 검색합니다. ⌘⇧D는 변경 검토 패널을 켜거나 끕니다. 앱이 관리하는 데몬의 MCP 주소는 ⌘O에서 확인합니다. **Linux**에서는 `budeul-ade serve --config FILE`만 실행하면 됩니다. GUI나 WebKit이 필요하지 않습니다.

### Claude Code 실행 설정

기존 작업 공간에도 [`workspace_settings`](docs/protocol.md#workspace-profiles)로 모델과 프로필을 저장할 수 있습니다. 헤드리스 환경에서는 [설정 전용 토큰](docs/linux.md#settings-client)을 발급합니다. DB 버전 4으로 올리기 전에 진행 중인 작업이 없는 상태에서 백업하세요.

**New Session**에서 허용된 **Model**을 선택하면 세션의 기본값이 됩니다. 입력창의 **Model**, **Effort**, **Permission mode**는 이번 실행에만 적용됩니다. 메뉴에는 Claude Code의 `dontAsk`, `plan`, `acceptEdits`, `manual` 같은 값을 그대로 표시합니다. 조절 아이콘으로 세션 기본값을 저장하고 Claude 설정에서 허용된 항목을 가져오거나 등록된 확장을 선택하세요. **Model**이 비활성화된 기존 작업 공간은 **Workspace settings**에서 사용할 모델과 프로필을 저장하세요. 운영자가 지정한 모델 목록이 있으면 그 범위에서 선택합니다. 새 폴더에서는 설치된 Claude Code에 모델 목록을 조회하고, 허용된 사용자 설정에서 전체 ID, `[1m]`, 모델별 Effort와 Permission mode를 읽습니다. **Refresh models**로 다시 조회할 수 있습니다. Claude Code login을 사용하면 CLI가 사용자 홈에서 인증과 대화 기록을 관리합니다. [개인 프로필과 격리 범위](docs/linux.md#personal-claude-code-profile)를 확인하세요. [MCP 설정과 승인](docs/protocol.md#execution-settings-and-permissions), [운영자 설정](docs/linux.md#claude-code-execution-policy)을 참고하세요.

[개인용 로컬 워크스페이스](docs/linux.md#personal-headless-workspace)는 `scripts/workspace.py local`로 만듭니다. 워크스페이스 자체는 만료되지 않습니다. [클라이언트별 권한](docs/linux.md#independent-local-mcp-clients)으로 worker, reviewer, settings를 구분합니다. 아래 예제는 이전 버전과 호환되는 임시 권한을 사용합니다.

## 모델 없이 실행하기

Linux 또는 macOS의 일반 사용자 계정에서 Rust 1.97 이상, C 컴파일러, Git, Python 3.9 이상을 사용합니다.

```sh
cargo build --locked
python3 scripts/smoke.py
```

실제 MCP 서버와 모의 CLI가 한 대화에서 두 번 응답합니다. 두 번째 결과가 `first -> second`이면 첫 번째 내용을 이어받은 것입니다.

## 브라우저에서 직접 실행하기

아래 예시는 실제 Claude Code가 설치돼 있고, 아래 [구독 인증](#claude-구독으로-인증하기) 절차대로 전용 인증 파일을 준비한 경우입니다. 처음에는 비어 있는 개인 작업 폴더에서 사용합니다.

```sh
cargo build --locked
python3 scripts/workspace.py init "$HOME/ade-demo" "$(command -v claude)"
```

처음 실행하기 전에 `$HOME/ade-demo/config.json`에 `model_env_file`의 절대 경로와 `"allow_followups": true`를 추가합니다. 기본값은 읽기 전용입니다. 파일 변경을 허용하려면 신뢰하는 폴더에서 `"tools": "edit"`로 설정하고, 변경 내용을 화면에서 확인할 파일은 `evidence_files`에 등록합니다.

```sh
target/debug/budeul-ade check --config "$HOME/ade-demo/config.json"
target/debug/budeul-ade serve --config "$HOME/ade-demo/config.json" --ui "$HOME/ade-console"
```

`$HOME/ade-console/open.html`을 열면 별도 로컬 포트로 연결됩니다. 재실행할 때는 새 콘솔 디렉터리를 사용합니다. 실행 파일은 현재 리스의 제어 권한을 가지므로 공유하지 마세요.

- **New Session**을 누르거나 첫 지시를 바로 입력합니다. Enter로 보내고 Shift+Enter로 줄을 바꿉니다.
- 실행 중에 **예약**을 누르면 현재 턴이 성공한 뒤 같은 대화에서 실행됩니다. 시작 전에는 **예약 철회**가 가능합니다.
- **실행 취소**는 종료를 요청합니다. 최종 상태가 `Cancelled`인지 확인합니다. 이전 편집은 남을 수 있습니다.
- **세션 종료**는 대화를 닫고 기록을 보존합니다. 입력했던 문장은 현재 탭의 메모리에만 표시됩니다. 새로고침하면 ADE가 기록한 답변과 진행 내역을 다시 불러옵니다.
- 이 화면과 MCP는 실행 슬롯 하나를 공유합니다. 리스 교체 후에는 기존 탭이 차단됩니다. 새 제어자는 [운영 안내](docs/linux.md#interactive-console)에 따라 다시 연결합니다.

## 세션을 확인하고 이어받기

기본 Worker가 보는 MCP 도구는 **5개**입니다. `workspace_capabilities`로
작업 공간을 확인하고 `session_open`으로 대화를 엽니다. `turn_start`로
작업을 맡기고 `turn_read`로 결과를 확인합니다. 같은 세션에서 다음 지시를
보내면 대화가 이어집니다. 중단하려면 `turn_cancel`을 호출합니다.

기존 호스트에서 세션 관리와 구독을 계속 쓰려면 운영자 설정에
`"worker_features":["sessions","events"]`를 추가합니다. 리스너를 재시작하고 다시 연결한 뒤
권한별로 `tools/list`를 확인하세요. [선택 도구와 이전 방법](docs/protocol.md#optional-tools-and-migration)에
설정, 승인 상태, 과거 세션 복구 옵션도 정리했습니다.

- Linux에서 [`exec_command`](docs/linux.md#read-only-development-commands)를 켜면 격리된 셸로 전체 작업 트리를 읽을 수 있습니다. 명령을 실행한 뒤 같은 `turn_read`로 종료 코드와 출력을 확인합니다. 별도 작업 공간에서만 켜세요.
- 파일 일부만 공유하려면 [`workspace_files`와 `workspace_read`](docs/protocol.md#read-approved-files-and-captured-evidence)를 사용하세요. `artifact_read`는 운영자가 공개한 실행 기록, 패치와 검사 로그를 읽습니다. `check_start`는 지정된 파일 스냅샷으로 독립 검사를 실행합니다.

- `workspace_capabilities`로 읽기·수정 권한과 검사 대상, 후속 지시 지원 여부를 확인합니다.
- `events`를 켜면 [MCP 이벤트 구독](docs/protocol.md#workspace-events-and-approval-alerts)으로 진행 상황을 확인합니다. 승인 대기 알림은 `approval_status`로 켭니다. 재연결할 때는 `workspace_events`에 마지막 커서를 지정합니다. [StoneTread 예제](examples/stonetread/README.md#watch-multiple-workspaces)는 두 기능을 모두 사용해 여러 작업 공간을 동시에 관찰합니다.
- `sessions`를 켜고 여러 세션의 최근 턴을 모을 때 [`session_history`](docs/protocol.md#batched-history)에 최대 50개 세션 ID를 지정합니다. 답변은 `include_answers`를 켜야 포함됩니다.
- 사용자가 직접 승인하거나 거절할 때는 별도 권한의 [StoneTread 리뷰어](examples/stonetread/README.md#human-approval-over-mcp)를 사용합니다.
- 제어자가 바뀌면 `workspace_capabilities`의 `execution_slot`에서 진행 중인 턴을 확인합니다. `sessions`를 켠 경우 `session_list`에서 지난 세션도 찾을 수 있습니다. 시작 응답만 유실됐다면 같은 요청 ID로 `turn_read`를 호출합니다.
- `turn_read`의 `view`를 `status`, `events`, `answer` 중 하나로 선택하면 결과를 나눠 받습니다. 다음 페이지에는 `next_page_token`을 `page_token`으로 넘깁니다. `status`와 `events`는 최대 5초까지 기다릴 수 있습니다.
- 운영자가 `allow_followups`를 켜면 `turn_followup`의 `queue`로 다음 지시 하나를 예약할 수 있습니다. 실행 중인 Claude Code에 즉시 전달되지는 않습니다. 원래 턴이 성공하고 예약자의 권한이 유효해야 새 턴이 시작됩니다.
- `turn_cancel` 뒤에는 최종 상태를 확인합니다. `unknown`이면 작업 공간을 격리하고 지시를 재실행하지 않습니다.

아래 명령은 예시 세션을 만들고 로컬 화면을 생성합니다. 매번 새 디렉터리를 지정합니다.

```sh
python3 scripts/smoke.py --dashboard "$PWD/target/ade-demo"
```

브라우저로 `target/ade-demo/index.html`을 엽니다. 예시 답변과 검사 기록은 오프라인용으로 만든 데이터입니다. `Output`에서 진행 내용과 최종 답변을 읽고, `History`에서 이전 턴을 선택합니다. `Changes`에는 허용된 파일의 줄별 변경이, `Tests`에는 수집된 검사 로그가 표시됩니다. `Details`에서 상태 전이와 증거 해시를 확인합니다.

```sh
budeul-ade dashboard --config "$HOME/ade-demo/config.json" --out "$HOME/ade-view" --watch
```

실행 중인 할당을 보려면 위 명령으로 [읽기 전용 화면](docs/linux.md#local-dashboard)을 만들고 `$HOME/ade-view/index.html`을 엽니다. 기본 화면에는 민감할 수 있는 출력과 패치가 포함됩니다. 상태만 보려면 `--metadata-only`를 추가합니다. 별도 웹 서버나 브라우저용 MCP 토큰은 필요 없습니다.

## Codex가 Claude Code를 제어하는 과정 검증하기

[Codex 연동 안내](docs/codex.md)를 참고하세요. `python3 scripts/test-codex.py`는 실제 Codex와 오프라인 CLI를 연결합니다. 별도의 `--model-env` 옵션으로 실제 Claude Code를 연결하고 `--edit`로 파일 수정과 패치 검증을 시험할 수 있습니다. 모두 실제 Codex 사용량이 발생합니다.

## StoneTread와 연결하기

같은 상위 디렉터리에 `stonetread` 저장소가 있고 Rust 1.100 이상이 설치돼 있다면 `python3 examples/stonetread/run.py`를 실행합니다. StoneTread 에이전트가 실제 MCP로 세션을 열고 두 번의 지시와 재요청을 보낸 뒤 대화가 이어졌는지 확인합니다. 기본 실행은 오프라인입니다. [실제 Claude Code 사용 예시](examples/stonetread/README.md)도 제공합니다.

호스트의 Claude Code를 StoneTread 제어 모델로 쓰는 기능은 개발용
[`ade-stonetread-dev` 예제](examples/stonetread/README.md#review-a-repository-with-a-live-model)에만 포함됩니다.
실제 모델 사용량이 발생합니다. 상태 확인과 결과 수집은 일반 `ade-stonetread`로 실행합니다.
VM에서 작업을 수행하는 Claude Code는 별도 인증을 사용합니다.

긴 작업에서는 `"worker_features":["events"]`를 켜고
[StoneTread 상태 알림](examples/stonetread/README.md#observe-a-long-running-request)을 사용합니다.
호스트가 `ade://workspace/turn-status`를 구독한 뒤 원래 요청의 상태를 확인합니다.
진행 로그만 늘어날 때는 모델을 다시 호출하지 않습니다.
[비교 예제](examples/stonetread/README.md#compare-model-calls-and-elapsed-time)로 같은 작업을 두 방식으로 관찰해 모델 호출 수와 경과 시간을 잴 수 있습니다.

[다중 VM 예제](examples/stonetread/multi-vm.md)는 첫 VM에서 Claude Code의 편집을 승인하고,
승인한 패치와 후보 커밋의 전체 트리가 일치하는지 확인한 뒤 별도 Linux VM에서 빌드하고 검사합니다.
마지막으로 새 읽기 전용 세션에서 PR을 검토합니다.

### GPT-6.1 Terra를 제어 모델로 사용하기

StoneTread의 OpenAI Responses 연동을 사용합니다. 아래 첫 번째 명령은 로컬 모의 응답으로 도구 호출 경로를 검사합니다. 두 번째는 실제 OpenAI와 Claude Code를 사용해 별도 임시 작업 폴더에서 파일 수정과 대화 기억을 확인합니다. 실제 모델 실행에는 사용 가능한 크레딧이 있는 `OPENAI_API_KEY`와 Claude 전용 인증 파일이 필요합니다.

```sh
python3 examples/stonetread/run.py --responses-fixture
python3 examples/stonetread/run.py --terra --model-env "$HOME/ade-private/model.json"
```

실모델 호출에 실패하면 해당 실행은 중단됩니다. 자세한 검증 범위는 [StoneTread 연동 문서](examples/stonetread/README.md)를 참조하세요.

## Claude 구독으로 인증하기

본인 전용 작업 환경에서 [`claude setup-token`](https://code.claude.com/docs/en/authentication#generate-a-long-lived-token)을 신뢰하는 터미널에서 실행하고 브라우저 인증을 직접 완료합니다. 비밀 관리 도구로 발급값을 작업 폴더와 세션 홈 밖의 전용 JSON 파일에 저장합니다. 파일은 ADE 실행 계정만 읽고 쓸 수 있게 `0600`으로 설정합니다.

```json
{"CLAUDE_CODE_OAUTH_TOKEN":"<generated-token>"}
```

`<generated-token>` 부분은 실제 발급값으로 교체합니다. 운영 설정의 `claude_path`에는 신뢰하는 Claude Code 실행 파일을, `model_env_file`에는 위 JSON 파일의 절대 경로를 지정합니다. `test_commands`는 비워 둡니다. `budeul-ade check --config <설정파일>`은 파일과 설정만 검사합니다. 토큰은 MCP 클라이언트용 인증 정보와 분리하고 대화·명령 인자·로그에 남기지 않습니다.

[Claude Code의 `--bare` 모드](https://code.claude.com/docs/en/headless#start-faster-with-bare-mode)는 구독 토큰을 읽지 않습니다. 이 토큰 하나만 설정한 경우 ADE는 `--safe-mode`를 사용합니다. 다른 인증값·서버 주소·사용자 지정 헤더·모델 환경 변수와 함께 설정할 수 없습니다. 기존 API·중계 경로에서는 `--bare`를 유지합니다. 별도 인증 파일을 사용하면 `--restricted`, 엄격한 MCP 설정, 슬래시 명령 비활성화, 기본 비대화식 권한 검사와 세션별 홈을 적용합니다.

## 운영할 때

[운영 명령](docs/linux.md#lease-commands)은 같은 제어자의 사용 기간 연장, 새 제어자로 인계, 권한 회수를 구분합니다. [시작 파일 검증](docs/linux.md#approved-snapshots)과 [Linux 독립 검사](docs/linux.md#independent-linux-checks)는 선택 사항입니다. `check_start`는 허용된 파일 사본만 격리 환경에 전달합니다. 여러 턴의 결과는 [export-range](docs/protocol.md#multi-turn-export)로 내보냅니다. 기존 설치는 [DB 변경점](docs/protocol.md#upgrades)을 먼저 확인합니다.


- 한 할당에는 한 작업 폴더만 둡니다. 세션마다 대화 기록은 분리되고, 같은 할당의 파일은 공유됩니다.
- 외부 에이전트에는 작업용 단기 토큰만 줍니다. 파일 수정과 테스트 명령은 운영자가 정한 범위에서만 엽니다.
- 응답이 끊기면 같은 요청 ID로 `turn_read`를 호출합니다. 실행 여부를 확인하지 못하면 `unknown`으로 기록하고 새 작업을 차단합니다.
- 패치와 테스트 기록의 원문은 로컬 관리 명령으로만 꺼냅니다. 변경을 반영하기 전에 별도 작업 공간에서 다시 검증합니다.

[설치와 설정](README.md) · [입출력과 복구](docs/protocol.md) · [Linux 격리 예시](docs/linux.md)

## 라이선스

budeul ADE에는 [Apache License 2.0](LICENSE)을 적용합니다. Claude Code는 자체 이용 조건에 따라 별도로 설치합니다.
