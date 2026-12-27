# AudioFlow

**Un mezclador de audio para Windows.** Junta tu micrófono, tus aplicaciones y tus
sonidos, y tú decides a dónde va cada uno: a tus auriculares, a Discord u OBS, a
una grabación, o a varios sitios a la vez.

*[Read it in English](README.md)*

![El mezclador, con micrófono, juego, chat de voz, música y soundboard](docs/images/mixer.png)

> **Estado: primera versión pública.** Se desarrolla y se prueba en Windows 11.
> Mira [qué falta por verificar](ROADMAP.md#not-verified-yet) antes de confiarle
> algo importante.

## Qué hace

- **Mezclador** con los canales y salidas que necesites. Un canal puede ser un
  micrófono, una aplicación, todo lo que suena en un dispositivo, el soundboard o
  el reproductor de música.
- **Micrófono virtual** a través de un cable virtual: los demás oyen tu mezcla, no
  solo tu voz.
- **Filtros** en tiempo real: supresión de ruido, ecualizador, puerta, compresor,
  de-esser, limitador y cambiador de voz.
- **Soundboard** con teclas que funcionan dentro de los juegos, texto a voz y tus
  propias grabaciones.
- **Grabación multipista**: a mano, automática cuando *tú* defines una regla, o
  después de que ocurra con el Replay Buffer. Todo está apagado hasta que lo
  activas.
- **Editor de audio** para recortar, limpiar y exportar.
- **Perfiles** para juegos, directos, pódcast o reuniones, que puedes compartir sin
  tus dispositivos ni nada personal.
- Español e inglés.

AudioFlow funciona sin cuenta y sin conexión, y no envía datos de uso a nadie.
→ [Privacidad](PRIVACY.md) (en inglés)

## Instalar

Necesitas Windows 10 de 64 bits (2004 o posterior) o Windows 11.

1. Descarga una de estas dos opciones de la página Releases de este repositorio:
   - `audioflow-<versión>-windows-x64-setup.exe` lo instala para tu usuario, sin
     permisos de administrador.
   - `audioflow-<versión>-windows-x64-portable.zip` lo guarda todo en su propia
     carpeta. Descomprímelo y abre `audioflow.exe`.
2. Opcional pero recomendable: comprueba la descarga con `SHA256SUMS.txt`.

   ```powershell
   Get-FileHash .\audioflow-<versión>-windows-x64-setup.exe -Algorithm SHA256
   ```

3. Los programas todavía no van firmados con un certificado, así que Windows
   SmartScreen puede decir que el editor es desconocido. Sigue solo si la suma
   coincide.

Para actualizar, instala la versión nueva encima: tus ajustes, sonidos y
grabaciones se quedan. Al desinstalar también, salvo que pidas borrar los ajustes;
las grabaciones no se borran nunca.

## Los primeros cinco minutos

1. El asistente pregunta para qué lo vas a usar y cuáles son tu micrófono y tus
   auriculares. Puedes saltarlo y abrirlo otra vez desde Inicio o Ajustes.
2. Nada sale hacia otras aplicaciones hasta que eliges un **cable virtual**. Es lo
   que hace falta para que Discord reciba tu mezcla: en
   *Dispositivos → Cables virtuales* están los que hay y cómo instalarlos.
3. En el **Mezclador**, los botones de letra de cada canal dicen a dónde va. Tu
   micrófono no se envía a tus auriculares, porque te oirías con eco.
4. El botón rojo **PÁNICO** (o `Ctrl+Alt+P`) corta al instante todo lo que sale
   hacia otras aplicaciones.
5. Al cerrar la ventana, AudioFlow sigue en la bandeja del sistema. Para salir,
   clic derecho en el icono → *Salir completamente*.

Las guías detalladas están en inglés: [mezclador](docs/mixer.md),
[cables virtuales](docs/virtual-cables.md), [filtros](docs/filters.md),
[soundboard](docs/soundboard.md), [grabación](docs/recording.md),
[editor](docs/editor.md), [atajos](docs/shortcuts.md) y
[solución de problemas](TROUBLESHOOTING.md).

## Licencia

AudioFlow se ofrece con la [licencia MIT](LICENSE-MIT) o la
[Apache License 2.0](LICENSE-APACHE), a tu elección. Las bibliotecas que usa tienen
las suyas: [avisos de terceros](THIRD_PARTY_NOTICES.md).

AudioFlow no está afiliado a Discord, OBS, VB-Audio, MyInstants ni ningún otro
producto mencionado. Sus nombres pertenecen a sus dueños.
