<p align="center"><img src="../desktop/icons/phoenix.svg" width="96" height="96" alt=""></p>

<h1 align="center">Clash Phoenix</h1>

<p align="center">
  <a href="../README.md">English</a> · <a href="README_zh.md">简体中文</a> ·
  <a href="README_fa.md">فارسی</a> · <a href="README_ja.md">日本語</a> ·
  <a href="README_ko.md">한국어</a> · <a href="README_pt.md">Português</a> ·
  <a href="README_ru.md">Русский</a>
</p>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="es/preview_light.png">
  <img src="es/preview_dark.png" alt="Clash Phoenix">
</picture>

Clash Phoenix es un cliente de escritorio nativo para Mihomo, Clash Rust y Meow, escrito en Rust y GPUI. Es un proyecto propio y sigue leyendo los mismos formatos de configuración y perfiles que Clash Verge, así que puedes traer tus perfiles.

Medido en la v2.6.1 en un equipo con Windows 11 (RTX 4070 SUPER) frente a la compilación en Tauri de Clash Verge Rev: Hogar queda lista en 220 ms frente a 577 ms y usa unos 81 MiB frente a 263 MiB de memoria. Una lista de 100k reglas aparece en 345 ms frente a 1,015 ms. Eso es solo en una máquina; el método está en [scripts/perf/GUIDE.md](../scripts/perf/GUIDE.md).

## Temas y enlaces de nodos

![Seis páginas de Hogar de Clash Phoenix lado a lado con distintos temas](es/themes.webp)

El selector de temas tiene 22 temas predefinidos con búsqueda y control por teclado, además de temas personalizados creados con diez colores. El logotipo, el icono de la bandeja, los gráficos y los editores de código siguen el tema.

![El cuadro de diálogo Añadir nodos creando un nuevo perfil a partir de enlaces pegados con reglas copiadas de otro perfil](es/add_nodes.png)

Puedes pegar enlaces compartidos (`ss`, `ssr`, `vmess`, `vless`, `trojan`, `anytls`, `hysteria`, `hysteria2`, `tuic`, `wireguard`, `http`, `socks`) o una lista en Base64 en un perfil existente o en uno nuevo. Las URL de suscripción web se siguen importando como suscripciones. Un perfil nuevo puede copiar las reglas, los proveedores de reglas y los grupos de proxy de otro perfil, y los grupos copiados usan los nodos del perfil nuevo. Los nodos añadidos sobreviven a las actualizaciones de la suscripción, aparecen en Editar nodos y dejan intactos los archivos YAML locales, comentarios incluidos.

## Elegir un núcleo

![El cuadro de diálogo Núcleo de Clash con Mihomo en ejecución y Clash Rust y Meow descargados](es/cores.png)

Mihomo viene incluido en la aplicación. En Ajustes > Núcleo de Clash también puedes descargar [Clash Rust](https://github.com/oxi-proxy/clash-rs) o [Meow](https://github.com/meow-rs/meow-rs), o la versión alfa de cualquiera de los tres, y cambiar entre ellos. Phoenix comprueba antes tu perfil con el núcleo nuevo. Si ese núcleo lo rechaza o no arranca, sigue funcionando el anterior.

Si tienes dudas, quédate con Mihomo. Los perfiles se escriben en su formato y es el que admite más tipos de nodo. Clash Rust añade Tor y los grupos Smart, que aprenden qué nodo funciona mejor con cada sitio. El editor de grupos ofrece Smart mientras Clash Rust está seleccionado; con los otros núcleos, un grupo así usa el nodo con menor latencia. Meow sigue las reglas y los ajustes de DNS de Mihomo más de cerca que Clash Rust. En Windows, Meow tarda unos seis segundos en iniciarse con TUN y se reinicia cada vez que activas o desactivas TUN.

| | Mihomo 1.19.36 | Clash Rust 0.14.1 | Meow 0.33.3 |
| --- | --- | --- | --- |
| `ss`, `vmess`, `vless`, `trojan`, `anytls`, `hysteria2`, `wireguard`, `socks5` | ✓ | ✓ | ✓ |
| `http` | ✓ | – | ✓ |
| `tuic` | ✓ | ✓ (versión 5) | – |
| `ssh` | ✓ | ✓ | – |
| `snell` | ✓ | – | ✓ (versión 3 y posteriores) |
| `ssr`, `hysteria`, `mieru` | ✓ | – | – |
| `tor` | – | ✓ (salvo en Windows ARM64) | – |
| `smux`, ECH, `encryption` de VLESS | ✓ | – | ✓ |
| DNS sobre QUIC, detección de dominios (sniffer) | ✓ | – | ✓ |
| Tipos de reglas de Mihomo | ✓ | la mayoría | ✓ |
| Grupos Smart | – | ✓ | – |

Ninguno acepta un perfil con un tipo de nodo que no conoce. Si a un núcleo solo le falta el transporte de un nodo, Meow también rechaza el perfil, mientras que Clash Rust lo carga y ese nodo no conecta. Phoenix entrega a estos dos los nodos VLESS con `network: http` y TLS como HTTP/2, que los servidores sing-box aceptan.

## Bloqueo de anuncios

![El cuadro de diálogo Bloqueo de anuncios con AdGuard DNS filter y EasyList añadidas a una suscripción](es/ad_blocking.png)

Elige listas de bloqueo para cada suscripción en Bloqueo de anuncios, dentro del menú ⋮ de su tarjeta. Hay 12 para elegir, entre ellas EasyList, EasyPrivacy, OISD, HaGeZi y AdGuard, y puedes pegar la URL de cualquier otro filtro Adblock, archivo hosts o lista de dominios. Phoenix las convierte en conjuntos de reglas de Mihomo, las renueva a diario y rechaza los dominios que coinciden antes de aplicar las reglas de la propia suscripción. Los sitios de Sitios permitidos siempre pasan, y un interruptor pausa el bloqueo.

Funciona en modo Regla y solo ve dominios. Los anuncios que vienen de la misma dirección que el contenido, como en YouTube, permanecen, y el sitio web de una empresa de rastreo puede quedar bloqueado junto con sus rastreadores. Lo que está en Aplicaciones sin proxy no se filtra.

## Instalación

Descarga una compilación desde [Releases](https://github.com/luminebitten/clash-phoenix/releases):

- Windows: `setup.exe` (x64, arm64). No está firmado, así que SmartScreen puede mostrar un aviso.
- macOS: `.dmg` (Intel, Apple Silicon). No está notarizado, así que Gatekeeper se quejará al abrirlo por primera vez.
- Linux: `.deb` y `.rpm` (x64, arm64, armv7). La compilación para armv7 solo funciona en Wayland.

La app busca actualizaciones una vez al día, las descarga en segundo plano y muestra un botón en la barra lateral cuando hay una lista para instalar. Puedes desactivarlo en Ajustes. Linux se probó en una máquina virtual con Sway en Wayland nativo. Hyprland y macOS no se han probado a mano.

Phoenix tiene su propio servicio y núcleo. En Linux y macOS, instala el servicio una vez después de actualizar desde la v2.8.0 o anterior, en Ajustes > Núcleo de Clash > Instalar servicio. Si también usas Clash Verge, elige puertos distintos y deja que una sola aplicación gestione el proxy del sistema, el DNS y TUN. Phoenix usa su propio directorio de configuración (`io.github.georg1ewifey.clash-phoenix`) y no toca el de Verge. En el primer inicio ofrece copiar las suscripciones y los ajustes de Clash Verge. También puedes hacerlo después en Ajustes > Ajustes avanzados de Phoenix.

## Atajos

| Windows / Linux | macOS | Acción |
| --- | --- | --- |
| `Ctrl+K` | `⌘K` | Ir a una página o un ajuste |
| `Ctrl+F` | `⌘F` | Enfocar la búsqueda en la página actual |
| `Ctrl+1` a `Ctrl+8` | `⌘1` a `⌘8` | Cambiar de página según el orden de la barra lateral |
| `Ctrl+,` | `⌘,` | Abrir Ajustes |
| `Ctrl+B` | `⌘B` | Mostrar u ocultar la barra lateral |
| `Ctrl+W` | `⌘W` | Ocultar ventana en la bandeja |

Los botones laterales del ratón van atrás y adelante entre páginas. Mantén pulsado el botón central y mueve para desplazarte, o haz clic una vez para seguir desplazándote hasta el siguiente clic. El desplazamiento con el botón central está desactivado en Linux, donde sirve para pegar.

Al hacer clic en el logotipo se abre la búsqueda por defecto. Ajustes > Clic en el logotipo permite cambiarlo al selector de temas, Hogar, Ajustes, mover la ventana en Windows, o no hacer nada en otros sistemas.

## Compilar

Instala Rust con rustup (la versión está fijada en [rust-toolchain.toml](../rust-toolchain.toml)) y las dependencias nativas que figuran en [CONTRIBUTING.md](../CONTRIBUTING.md#development-setup).

```sh
cargo xtask prepare --release
cargo build --locked --release -p clash-phoenix
cargo xtask package
```

`prepare` descarga Mihomo y los archivos de ejecución incluidos (utilidades del servicio, bases de datos geo); déjalos junto al binario. `package` genera un archivo portable (o un paquete `.app` en macOS) en `target/release/dist`. Pasa `--installer` si también quieres los instaladores de cada plataforma.

Al subir una etiqueta de versión, GitHub Actions compila y publica todos los destinos; consulta [Publicación](../CONTRIBUTING.md#releasing).

## Créditos

Partió de [Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev) en el commit [65ebc190](https://github.com/clash-verge-rev/clash-verge-rev/commit/65ebc19020012b793ff3d48ad273aa648b57635c). Usa [Mihomo](https://github.com/MetaCubeX/mihomo), [Clash Rust](https://github.com/oxi-proxy/clash-rs), [Meow](https://github.com/meow-rs/meow-rs), [clash-verge-service-ipc](https://github.com/clash-verge-rev/clash-verge-service-ipc), [GPUI](https://github.com/zed-industries/gpui), [GPUI Component](https://github.com/longbridge/gpui-component) y [Maple Mono](https://github.com/subframe7536/maple-font). Los temas integrados usan la paleta de [Rosé Pine](https://rosepinetheme.com/en/palette/) y otras. Todas las fuentes, con sus licencias y atribuciones completas, están en [docs/NOTICE.md](NOTICE.md).

[Privacidad](../PRIVACY.md) · [Contribuir](../CONTRIBUTING.md) · [Cambios](../Changelog.md) · [GPL-3.0](../LICENSE)
