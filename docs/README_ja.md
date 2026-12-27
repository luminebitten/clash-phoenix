<p align="center"><img src="../desktop/icons/phoenix.svg" width="96" height="96" alt=""></p>

<h1 align="center">Clash Phoenix</h1>

<p align="center">
  <a href="../README.md">English</a> · <a href="README_zh.md">简体中文</a> ·
  <a href="README_es.md">Español</a> · <a href="README_fa.md">فارسی</a> ·
  <a href="README_ko.md">한국어</a> · <a href="README_pt.md">Português</a> ·
  <a href="README_ru.md">Русский</a>
</p>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="ja/preview_light.png">
  <img src="ja/preview_dark.png" alt="Clash Phoenix">
</picture>

Clash Phoenix は Rust と GPUI で書いた Mihomo、Clash Rust、Meow 向けのネイティブデスクトップクライアント。独立したプロジェクトだが、設定やプロファイルの形式は Clash Verge と同じものを読めるので、そのまま移行できる。

v2.6.1 を Windows 11 環境（RTX 4070 SUPER）1 台で Clash Verge Rev の Tauri 版と比べたところ、ホームが操作できるようになるまで 220 ms 対 577 ms、メモリ使用量は約 81 MiB 対 263 MiB。10万件のルール一覧が表示されるまでは 345 ms 対 1,015 ms だった。あくまで 1 台での実測で、計測方法は [scripts/perf/GUIDE.md](../scripts/perf/GUIDE.md) にまとめてある。

## テーマとノードリンク

![異なるテーマの Clash Phoenix のホーム画面を 6 つ並べた画像](ja/themes.webp)

テーマ選択画面には 22 個のプリセットがあり、検索やキーボード操作に対応している。10 色からカスタムテーマを作ることもできる。ロゴ、トレイアイコン、グラフ、コードエディタもテーマに合わせて変わる。

![「ノードを追加」ダイアログで貼り付けたリンクから新しいプロファイルを作成し、別のプロファイルからルールをコピーしている画面](ja/add_nodes.png)

共有リンク（`ss`、`ssr`、`vmess`、`vless`、`trojan`、`anytls`、`hysteria`、`hysteria2`、`tuic`、`wireguard`、`http`、`socks`）や Base64 リストを、既存のプロファイルにも新規プロファイルにも貼り付けられる。サブスクリプション URL はこれまでどおりサブスクリプションとしてインポートされる。新規プロファイルでは別のプロファイルからルール、ルールプロバイダー、プロキシグループをコピーでき、コピーしたグループは新しいプロファイルのノードを使う。追加したノードはサブスクリプションの更新後も残り、「ノードを編集」に表示され、ローカルの YAML ファイルはコメントも含めて変更しない。

## コアの選択

![Mihomo が動作中で、Clash Rust と Meow をダウンロード済みの「Clashコア」ダイアログ](ja/cores.png)

Mihomo はアプリに同梱されている。「設定」>「Clashコア」から [Clash Rust](https://github.com/oxi-proxy/clash-rs) や [Meow](https://github.com/meow-rs/meow-rs)、さらに 3 つそれぞれのアルファ版をダウンロードして切り替えられる。Phoenix はまず新しいコアでプロファイルを検証する。コアがプロファイルを拒否した場合や起動に失敗した場合は、それまでのコアが動き続ける。

迷ったら Mihomo のままでよい。プロファイルは Mihomo の形式で書かれ、対応するノードの種類も最も多い。Clash Rust では Tor と、サイトごとに最適なノードを学習する Smart グループが使える。Clash Rust を選んでいる間はグループエディタで Smart を選択でき、ほかのコアではそうしたグループは遅延が最も低いノードを使う。Meow はルールと DNS 設定の対応が Clash Rust よりも Mihomo に近い。Windows の Meow は TUN を有効にした状態での起動に約 6 秒かかり、TUN のオンとオフを切り替えるたびに再起動する。

| | Mihomo 1.19.36 | Clash Rust 0.14.1 | Meow 0.33.3 |
| --- | --- | --- | --- |
| `ss`、`vmess`、`vless`、`trojan`、`anytls`、`hysteria2`、`wireguard`、`socks5` | ✓ | ✓ | ✓ |
| `http` | ✓ | – | ✓ |
| `tuic` | ✓ | ✓（バージョン 5） | – |
| `ssh` | ✓ | ✓ | – |
| `snell` | ✓ | – | ✓（バージョン 3 以降） |
| `ssr`、`hysteria`、`mieru` | ✓ | – | – |
| `tor` | – | ✓（Windows ARM64 を除く） | – |
| `smux`、ECH、VLESS の `encryption` | ✓ | – | ✓ |
| DNS over QUIC、ドメインの検出（sniffer） | ✓ | – | ✓ |
| Mihomo のルールの種類 | ✓ | 大部分 | ✓ |
| Smart グループ | – | ✓ | – |

どのコアも、知らない種類のノードを含むプロファイルは受け付けない。ノードの種類には対応していてもトランスポートに対応していない場合、Meow はプロファイルを拒否し、Clash Rust は読み込むがそのノードは接続できない。`network: http` と TLS を使う VLESS ノードは、Phoenix がこの 2 つのコアには HTTP/2 として渡す。sing-box のサーバーはこれを受け付ける。

## 広告ブロック

![サブスクリプションに AdGuard DNS filter と EasyList を追加した「広告ブロック」ダイアログ](ja/ad_blocking.png)

プロファイルカードの ⋮ メニューから「広告ブロック」を開くと、サブスクリプションごとにブロックリストを選べる。EasyList、EasyPrivacy、OISD、HaGeZi、AdGuard など 12 個を用意しており、ほかの Adblock フィルター、hosts ファイル、ドメイン一覧の URL も貼り付けられる。Phoenix はリストを Mihomo のルールセットに変換して毎日更新し、一致したドメインをサブスクリプション自身のルールより先に拒否する。「許可するサイト」には常に接続でき、スイッチひとつでブロックを一時停止できる。

ルールモードで動作し、判断できるのはドメインだけだ。YouTube のようにコンテンツと同じ場所から配信される広告は残り、トラッキング会社自身のサイトもトラッカーと一緒にブロックされることがある。「プロキシを使わないアプリ」は対象外になる。

## インストール

[Releases](https://github.com/luminebitten/clash-phoenix/releases) からビルドをダウンロードする：

- Windows：`setup.exe`（x64、arm64）。コード署名していないため SmartScreen の警告が出ることがある。
- macOS：`.dmg`（Intel、Apple Silicon）。公証していないため初回起動時に Gatekeeper が警告を出す。
- Linux：`.deb` と `.rpm`（x64、arm64、armv7）。armv7 ビルドは Wayland のみ対応。

アプリは 1 日 1 回アップデートを確認してバックグラウンドでダウンロードし、インストール準備ができたらサイドバーにボタンを出す。不要なら「設定」でオフにできる。Linux は VM 上のネイティブ Wayland 環境の Sway で動作確認した。Hyprland と macOS はまだ手動で確認していない。

Phoenix は独自のサービスとコアを使う。Linux と macOS では、v2.8.0 以前から更新したあとに「設定」>「Clashコア」>「サービスをインストール」でサービスを一度インストールすること。Clash Verge と同時に使う場合は別々のポートを指定し、システムプロキシ、DNS、TUN の管理はどちらか一方に任せること。Phoenix は独自の設定ディレクトリ（`io.github.georg1ewifey.clash-phoenix`）を使い、Verge の設定には触らない。初回起動時に Clash Verge のサブスクリプションと設定をコピーするか確認する。後から「設定」>「Phoenix 詳細設定」でも実行できる。

## ショートカット

| Windows / Linux | macOS | 操作 |
| --- | --- | --- |
| `Ctrl+K` | `⌘K` | ページや設定へ移動 |
| `Ctrl+F` | `⌘F` | 現在のページの検索欄にフォーカス |
| `Ctrl+1` ～ `Ctrl+8` | `⌘1` ～ `⌘8` | サイドバーの並び順でページを切り替え |
| `Ctrl+,` | `⌘,` | 設定を開く |
| `Ctrl+B` | `⌘B` | サイドバーの表示を切り替え |
| `Ctrl+W` | `⌘W` | ウィンドウをトレイに隠す |

マウスのサイドボタンでページを戻ったり進んだりできる。中ボタンを押しながら動かすとスクロールでき、一度クリックすれば次にクリックするまでスクロールが続く。Linux では中ボタンが貼り付けに使われるため、中ボタンスクロールは無効になっている。

ロゴをクリックすると、デフォルトでは検索が開く。「設定」>「ロゴのクリック」で、テーマ選択画面、ホーム、設定、Windows ではウィンドウを移動、その他の OS では何もしないように変更できる。

## ビルド

rustup で Rust を入れ（バージョンは [rust-toolchain.toml](../rust-toolchain.toml) に固定）、[CONTRIBUTING.md](../CONTRIBUTING.md#development-setup) にあるネイティブの依存パッケージをインストールする。

```sh
cargo xtask prepare --release
cargo build --locked --release -p clash-phoenix
cargo xtask package
```

`prepare` は Mihomo と同梱のランタイムファイル（サービス補助ツールや geo データベース）をダウンロードするので、バイナリと同じ場所に置いておく。`package` は `target/release/dist` にポータブルアーカイブ（macOS は `.app` バンドル）を出力する。各プラットフォーム用のインストーラーも欲しい場合は `--installer` を付ける。

バージョンタグをプッシュすると GitHub Actions が全ターゲットをビルドして公開する。詳しくは[リリース手順](../CONTRIBUTING.md#releasing)を参照。

## クレジット

[Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev) の [65ebc190](https://github.com/clash-verge-rev/clash-verge-rev/commit/65ebc19020012b793ff3d48ad273aa648b57635c) を出発点としている。[Mihomo](https://github.com/MetaCubeX/mihomo)、[Clash Rust](https://github.com/oxi-proxy/clash-rs)、[Meow](https://github.com/meow-rs/meow-rs)、[clash-verge-service-ipc](https://github.com/clash-verge-rev/clash-verge-service-ipc)、[GPUI](https://github.com/zed-industries/gpui)、[GPUI Component](https://github.com/longbridge/gpui-component)、[Maple Mono](https://github.com/subframe7536/maple-font) を使用している。組み込みテーマには [Rosé Pine](https://rosepinetheme.com/en/palette/) などのパレットを使っている。すべての出典とライセンス、クレジットの詳細は [docs/NOTICE.md](NOTICE.md) を参照。

[プライバシー](../PRIVACY.md) · [コントリビューション](../CONTRIBUTING.md) · [変更履歴](../Changelog.md) · [GPL-3.0](../LICENSE)
