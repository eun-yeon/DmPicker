<h1>
  <img src="crates/dmpicker-app/assets/icon.ico" alt="" width="70" valign="middle">
  &nbsp;DM PICKER
</h1>

DJMAX RESPECT V 곡 검색부터 V-Archive 기록 등록까지

[![GitHub release](https://img.shields.io/github/v/release/eun-yeon/DmPicker?logo=github)](https://github.com/eun-yeon/DmPicker/releases)
[![GitHub downloads](https://img.shields.io/github/downloads/eun-yeon/DmPicker/total?logo=github)](https://github.com/eun-yeon/DmPicker/releases/latest)
[![GitHub license](https://img.shields.io/github/license/eun-yeon/DmPicker?logo=github)](LICENSE)

[다운로드](https://github.com/eun-yeon/DmPicker/releases/latest) | [소개](https://djmax.gg/dmpicker) | [사용 가이드](https://djmax.gg/dmpicker/guide)

<img src=".github/assets/search.webp" alt="DM PICKER 검색창에 검색어를 입력하면 곡 목록이 나타나는 화면" width="600">

## 기능

<table>
  <tr>
    <td><a href="https://djmax.gg/dmpicker/guide/search">곡 검색 후 이동</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/move">무작위로 고르기</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/filter">기록 필터와 정렬</a></td>
  </tr>
  <tr>
    <td><a href="https://djmax.gg/dmpicker/guide/saved">즐겨찾기와 프리셋</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/keyword">내 키워드와 검색 제외</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/playlist">플레이리스트</a></td>
  </tr>
  <tr>
    <td><a href="https://djmax.gg/dmpicker/guide/connect">V-Archive 연결</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/auto">자동 성과 등록</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/scan">콜렉션 스캔</a></td>
  </tr>
  <tr>
    <td><a href="https://djmax.gg/dmpicker/guide/client">최근 등록과 최근 플레이</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/ban">밴 화면에 상수 표시</a></td>
    <td><a href="https://djmax.gg/dmpicker/guide/live">방송 화면에 띄우기</a></td>
  </tr>
</table>

## 설치하기

1. [최신 버전](https://github.com/eun-yeon/DmPicker/releases/latest)의 `DmPicker.exe`를 다운로드합니다.
2. 원하는 폴더로 옮긴 다음 실행합니다.
3. Windows 보호 창이 나타나면 **추가 정보**를 클릭한 다음 **실행**을 클릭합니다.

Windows 10 이상과 인터넷 연결이 필요합니다.

## 게임 접근과 외부 통신

게임 화면을 읽고 키 입력과 마우스 포인터 이동만 보냅니다.

게임 파일과 메모리에는 접근하지 않습니다.

| 연결하는 곳 | 용도 |
| --- | --- |
| DJMAX.GG | 곡 정보와 검색어, 자켓, 레벨과 서열, 패턴 특성, 플레이리스트 |
| V-Archive | 기록 불러오기와 성과 등록, 직접 연결한 경우에만 |
| GitHub | 새 버전 확인 |

## 저장되는 정보와 제거

| 위치 | 저장되는 정보 |
| --- | --- |
| `%APPDATA%\DmPicker` | 설정, 곡 데이터, V-Archive 조회 토큰과 기록 |
| `사진\DM PICKER\Screenshots` | 자동 성과 스크린샷 |

**중요:** `%APPDATA%\DmPicker\settings.json`에는 조회 토큰이 있으므로 다른 사람에게 보내지 마십시오.

### 앱 제거하기

1. 알림 영역의 아이콘을 오른쪽 클릭한 다음 **Windows 시작 시 실행**이 켜져 있으면 끕니다.
2. 같은 메뉴에서 **종료**를 선택합니다.
3. `DmPicker.exe`와 `%APPDATA%\DmPicker` 폴더를 삭제합니다.
4. 스크린샷도 삭제하려면 `사진\DM PICKER` 폴더를 삭제합니다.

V-Archive에 등록한 기록은 삭제되지 않습니다.

## 빌드하기

```bash
git clone https://github.com/eun-yeon/DmPicker.git
cd DmPicker
cargo build --release
```

실행 파일은 `target/release/DmPicker.exe`에 생성됩니다.

## 라이선스

[GPL-3.0](LICENSE) | [NOTICE](licenses/NOTICE.txt)

NEOWIZ와 관련 없는 비공식 유틸리티입니다.
