# Budeul ADE

에이전트가 준비된 작업 공간에서 Claude Code 대화를 열고, 지시를 보내고, 진행 상태와 결과를 확인하는 MCP 서버입니다. 서버를 재시작해도 별도 감독 프로세스가 실행 중인 턴을 추적합니다.

## 모델 없이 실행하기

Linux 또는 macOS의 일반 사용자 계정에서 Rust 1.97 이상, C 컴파일러, Git, Python 3.9 이상을 사용합니다.

```sh
cargo build --locked
python3 scripts/smoke.py
```

실제 MCP 서버와 모의 CLI가 한 대화에서 두 번 응답합니다. 두 번째 결과가 `first -> second`이면 첫 번째 내용을 이어받은 것입니다.

## Claude 구독으로 인증하기

본인 전용 작업 환경에서 [`claude setup-token`](https://code.claude.com/docs/en/authentication#generate-a-long-lived-token)을 신뢰하는 터미널에서 실행하고 브라우저 인증을 직접 완료합니다. 비밀 관리 도구로 발급값을 작업 폴더와 세션 홈 밖의 전용 JSON 파일에 저장합니다. 파일은 ADE 실행 계정만 읽고 쓸 수 있게 `0600`으로 설정합니다.

```json
{"CLAUDE_CODE_OAUTH_TOKEN":"<generated-token>"}
```

`<generated-token>` 부분은 실제 발급값으로 교체합니다. 운영 설정의 `claude_path`에는 신뢰하는 Claude Code 실행 파일을, `model_env_file`에는 위 JSON 파일의 절대 경로를 지정합니다. `test_commands`는 비워 둡니다. `budeul-ade check --config <설정파일>`은 파일과 설정만 검사합니다. 토큰은 MCP 클라이언트용 인증 정보와 분리하고 대화·명령 인자·로그에 남기지 않습니다.

[Claude Code의 `--bare` 모드](https://code.claude.com/docs/en/headless#start-faster-with-bare-mode)는 구독 토큰을 읽지 않습니다. 이 토큰 하나만 설정한 경우 ADE는 `--safe-mode`를 사용합니다. 다른 인증값·서버 주소·사용자 지정 헤더·모델 환경 변수와 함께 설정할 수 없습니다. 기존 API·중계 경로에서는 `--bare`를 유지합니다. 모든 방식에 `--restricted`, 엄격한 MCP 설정, 슬래시 명령 비활성화, 비대화식 권한 검사와 세션별 홈을 적용합니다.

## 운영할 때

- 한 할당에는 한 작업 폴더만 둡니다. 세션마다 대화 기록은 분리되고, 같은 할당의 파일은 공유됩니다.
- 외부 에이전트에는 작업용 단기 토큰만 줍니다. 파일 수정과 테스트 명령은 운영자가 정한 범위에서만 엽니다.
- 응답이 끊기면 같은 요청 ID로 `turn_read`를 호출합니다. 실행 여부를 확인하지 못하면 `unknown`으로 기록하고 새 작업을 차단합니다.
- 패치와 테스트 기록의 원문은 로컬 관리 명령으로만 꺼냅니다. 변경을 반영하기 전에 별도 작업 공간에서 다시 검증합니다.

[설치와 설정](README.md) · [입출력과 복구](docs/protocol.md) · [Linux 격리 예시](docs/linux.md)

## 라이선스

Budeul ADE에는 [Apache License 2.0](LICENSE)을 적용합니다. Claude Code는 자체 이용 조건에 따라 별도로 설치합니다.
