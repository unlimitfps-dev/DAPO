# dapo

Windows 桌面 YouTube 音樂播放器，以 Rust、egui、Symphonia、rodio 與 yt-dlp 製作。

## 如何安裝

外部依賴庫 (需額外自行下載)
- [yt-dlp](https://github.com/yt-dlp/yt-dlp)

程式結構：
```text
/
├── dapo.exe
└── lib/
    └── yt-dlp.exe
```

## 需求

- Rust 工具鏈（`cargo`）
- [yt-dlp](https://github.com/yt-dlp/yt-dlp)
- 可播放音訊的輸出裝置

發佈時可將執行檔與 yt-dlp 整理為：

```text
Dapo/
├── dapo.exe
├── lib/
│   └── yt-dlp.exe
└── settings/
    └── settings.ini
```

程式會優先從執行檔旁 `lib` 目錄的 `yt-dlp.exe` 尋找工具，也支援 `lib/yt-dlp/yt-dlp.exe`，找不到才使用 `PATH`。開發執行時也會從專案目錄的 `lib` 尋找。若右上方顯示「SETUP REQUIRED」，可按「Setup now」下載並安裝 yt-dlp。在 YouTube 輸入欄下方按「Update」可檢查 yt-dlp 最新 release；若有新版，程式會下載、驗證並更新執行檔。加入 YouTube 影片或播放清單網址後，yt-dlp 會讀取影片曲名、作者與縮圖；播放清單中的影片會逐首加入佇列，播放清單網址不會直接當成音訊來源。播放時以 HTTPS Range 請求分段讀取，背景由 Symphonia 解碼並預緩衝，再交給 rodio 播放；音訊片段只暫存在記憶體，不建立完整音檔或暫存檔。若串流網址過期或伺服器暫拒 Range 請求，程式會重新解析網址並重試。不支援 Range 的來源會回報錯誤。mpv 與 FFmpeg 不再是播放需求。

播放模式、音量、Overlay 開關、位置及不透明度會保存至 `settings/settings.ini`，下次啟動時自動載入。可在 Settings 頁面最上方開啟或關閉 Now Playing Overlay。

視窗圖標使用 `assets/icon.png`，Windows 執行檔圖標使用 `assets/icon.ico`；更新圖標時請同步更新兩個檔案。

## 執行

```powershell
cargo run
```

使用底部播放控制列可播放／暫停、停止、切換下一首、拖曳曲目時間軸、調整音量，並依序切換一般（按佇列播放至最後一首後停止）、單曲循環、全部循環與隨機播放模式。播放佇列標題列右側的「Clear」按鈕可清空所有曲目並停止播放。Windows 媒體卡片也會顯示目前曲名、作者、封面及播放狀態，並支援播放、暫停、停止、上一首、下一首與跳轉控制。設定頁可調整 Overlay 的螢幕位置與不透明度。主視窗失焦且已有曲目時，會顯示無邊框的最上層「Now Playing」視窗，呈現曲名、作者與縮圖。

Windows 啟動時會建立或更新目前使用者開始功能表中的 `dapo` 捷徑，並以執行檔內嵌的 `assets/icon.ico` 作為應用程式圖示，供系統媒體卡片識別名稱與圖示。

## 測試與發布建置

```powershell
cargo test
cargo build --release
```
