//! «Cables virtuales» assistant: which virtual-cable products are installed,
//! how many cables each gives, and how to get more.
//!
//! AudioFlow cannot create audio devices by itself (that needs a signed kernel
//! driver, see `driver/README.md`). The free VB-Audio products are downloaded
//! from vb-audio.com and their official setup is run elevated, after checking
//! its Authenticode signature; donation-gated or paid products open their
//! official page instead.

use audioflow_i18n::{lookup, tr, trf};
use std::sync::mpsc::{channel, Receiver};

use audioflow_engine::EndpointInfo;
use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::palette;

enum Action {
    /// Download this zip and run the setup inside (free products).
    Install { url: &'static str },
    /// Open the official page (donationware / paid).
    Page,
}

struct Product {
    name: &'static str,
    /// Lower-case fragments of the endpoint interface name identifying it.
    detect: &'static [&'static str],
    cables: &'static str,
    license: &'static str,
    page: &'static str,
    action: Action,
    note: &'static str,
}

const PRODUCTS: &[Product] = &[
    Product {
        name: "VB-CABLE",
        detect: &["vb-audio virtual cable"],
        cables: "1 (CABLE Input / Output)",
        license: "Gratis (donationware)",
        page: "https://vb-audio.com/Cable/",
        action: Action::Install {
            url: "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip",
        },
        note: "",
    },
    Product {
        name: "VB-CABLE A+B",
        detect: &["vb-audio cable a", "vb-audio cable b"],
        cables: "2 (CABLE-A, CABLE-B)",
        license: "Donativo (enlace de descarga tras donar)",
        page: "https://vb-audio.com/Cable/",
        action: Action::Page,
        note: "",
    },
    Product {
        name: "VB-CABLE C+D",
        detect: &["vb-audio cable c", "vb-audio cable d"],
        cables: "2 (CABLE-C, CABLE-D)",
        license: "Donativo (enlace de descarga tras donar)",
        page: "https://vb-audio.com/Cable/",
        action: Action::Page,
        note: "",
    },
    Product {
        name: "Hi-Fi Cable",
        detect: &["hi-fi cable"],
        cables: "1 (Hi-Fi Cable Input / Output)",
        license: "Gratis (donationware)",
        page: "https://vb-audio.com/Cable/",
        action: Action::Install {
            url: "https://download.vb-audio.com/Download_CABLE/HiFiCableAsioBridgeSetup_v1007.zip",
        },
        note: "Versión de 2014 (oficialmente hasta Windows 8): puede no funcionar en Windows 11.",
    },
    Product {
        name: "Voicemeeter (Banana / Potato)",
        detect: &["voicemeeter"],
        cables: "Banana: 2 entradas virtuales · Potato: 3",
        license: "Donationware",
        page: "https://vb-audio.com/Voicemeeter/",
        action: Action::Page,
        note: "Sus entradas virtuales (VAIO, AUX, VAIO3) sirven como cables.",
    },
    Product {
        name: "Virtual Audio Cable (VAC)",
        detect: &["virtual audio cable (", "line 1 (virtual audio cable"],
        cables: "Hasta 256, configurable",
        license: "De pago (Eugene Muzychenko)",
        page: "https://vac.muzychenko.net/en/",
        action: Action::Page,
        note: "La opción para tener muchos cables a la vez.",
    },
];

/// PowerShell run for "Descargar e instalar". Arguments: zip URL and product
/// name. Exit codes: 0 ok, 2 bad signature, 3 cancelled, 1 other error.
const INSTALL_SCRIPT: &str = r#"
param([string]$Url, [string]$Name)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
try {
    $dir = Join-Path $env:TEMP ('AudioFlow-cables\' + ($Name -replace '[^A-Za-z0-9]', ''))
    if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
    New-Item -ItemType Directory -Force $dir | Out-Null
    $zip = Join-Path $dir 'pack.zip'
    Write-Output "Downloading $Url"
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $zip
    Expand-Archive -Path $zip -DestinationPath $dir -Force
    $arm = $env:PROCESSOR_ARCHITECTURE -eq 'ARM64'
    $patterns = if ($arm) { @('*arm64*.exe', '*Setup*.exe', '*.exe') } else { @('*_x64.exe', '*x64*.exe', '*Setup*.exe', '*.exe') }
    $exe = $null
    foreach ($p in $patterns) {
        $exe = Get-ChildItem $dir -Recurse -Filter $p | Select-Object -First 1
        if ($exe) { break }
    }
    if (-not $exe) { Write-Output 'The package has no installer inside.'; exit 1 }
    $sig = Get-AuthenticodeSignature $exe.FullName
    $subject = if ($sig.SignerCertificate) { $sig.SignerCertificate.Subject } else { '' }
    if ($sig.Status -ne 'Valid' -or $subject -notmatch 'Vincent Burel|VB-Audio') {
        Write-Output "Invalid signature ($($sig.Status), $subject): not run."
        exit 2
    }
    Write-Output "Valid signature: $subject"
    Write-Output "Running $($exe.Name) as administrator..."
    try {
        $p = Start-Process -FilePath $exe.FullName -WorkingDirectory $exe.DirectoryName -Verb RunAs -Wait -PassThru
    } catch {
        Write-Output 'Cancelled (administrator permission was not granted).'
        exit 3
    }
    Write-Output "Installer finished (code $($p.ExitCode))."
    exit 0
} catch {
    Write-Output "Error: $($_.Exception.Message)"
    exit 1
}
"#;

#[derive(Default)]
pub struct CablesState {
    pub open: bool,
    job: Option<(String, Receiver<(i32, String)>)>,
    last: Option<(String, i32, String)>,
}

fn installed(eps: &[EndpointInfo], p: &Product) -> usize {
    let mut names: Vec<String> = eps
        .iter()
        .filter(|e| {
            let n = format!("{} {}", e.interface_name, e.name).to_lowercase();
            p.detect.iter().any(|d| n.contains(d))
        })
        .map(|e| e.interface_name.clone())
        .collect();
    names.sort();
    names.dedup();
    names.len()
}

fn open_url(url: &str) {
    let _ = std::process::Command::new("explorer").arg(url).spawn();
}

fn start_install(app: &mut AudioFlowApp, name: &'static str, url: &'static str) {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let script = std::env::temp_dir().join("audioflow-install-cable.ps1");
        // BOM: Windows PowerShell 5.1 reads BOM-less scripts as ANSI.
        let result = std::fs::write(&script, format!("\u{feff}{INSTALL_SCRIPT}"))
            .map_err(|e| e.to_string())
            .and_then(|_| {
                let mut cmd = std::process::Command::new("powershell.exe");
                cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                    .arg(&script)
                    .args(["-Url", url, "-Name", name]);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    cmd.creation_flags(CREATE_NO_WINDOW);
                }
                cmd.output().map_err(|e| e.to_string())
            });
        let msg = match result {
            Ok(out) => (
                out.status.code().unwrap_or(1),
                String::from_utf8_lossy(&out.stdout).trim().to_string(),
            ),
            Err(e) => (1, e),
        };
        let _ = tx.send(msg);
    });
    app.cables.job = Some((name.to_string(), rx));
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    if let Some((name, rx)) = &app.cables.job {
        if let Ok((code, out)) = rx.try_recv() {
            app.cables.last = Some((name.clone(), code, out));
            app.cables.job = None;
            app.with_engine(|e| e.refresh_endpoints());
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
    let eps = app.endpoints.clone();
    super::card(ui, pal.card, |ui| {
        ui.vertical(|ui| {
            let header = egui::CollapsingHeader::new(RichText::new(tr!("🔗 Cables virtuales: añadir más")).strong().size(16.0))
                .id_salt("cables-section")
                .default_open(app.cables.open)
                .show(ui, |ui| {
                    ui.label(RichText::new(tr!("Un cable virtual es un par de dispositivos: lo que suena en «… Input» sale por «… Output». Sirven para enviar audio de AudioFlow a otras apps (p. ej. un micrófono virtual para Discord). Para meter el audio de una app en AudioFlow ya no hace falta cable: en el mezclador elige la fuente «Aplicaciones».")).weak());
                    ui.label(RichText::new(tr!("Windows solo permite crear dispositivos de audio con un controlador firmado; AudioFlow instala los oficiales de VB-Audio (gratis) o te lleva a la página de los de donativo / pago.")).weak().small());
                    ui.add_space(6.0);
                    egui::Grid::new("cables-grid").striped(true).spacing([14.0, 6.0]).show(ui, |ui| {
                        for h in [tr!("Producto"), tr!("Estado"), "Cables", tr!("Licencia"), ""] {
                            ui.label(RichText::new(h).weak());
                        }
                        ui.end_row();
                        for p in PRODUCTS {
                            let r = ui.label(RichText::new(p.name).strong());
                            if !p.note.is_empty() {
                                r.on_hover_text(lookup(p.note));
                            }
                            let n = installed(&eps, p);
                            if n > 0 {
                                crate::widgets::chip(ui, tr!("instalado"), pal.ok);
                            } else {
                                crate::widgets::chip(ui, tr!("no instalado"), pal.text_dim);
                            }
                            ui.label(lookup(p.cables));
                            ui.label(RichText::new(lookup(p.license)).small());
                            let busy = app.cables.job.is_some();
                            ui.horizontal(|ui| match p.action {
                                Action::Install { url } if n == 0 => {
                                    if ui
                                        .add_enabled(!busy, egui::Button::new(tr!("⬇ Descargar e instalar")))
                                        .on_hover_text(trf!("Descarga {url}, comprueba la firma de VB-Audio y ejecuta su instalador oficial (pedirá permiso de administrador). Después hay que reiniciar Windows."))
                                        .clicked()
                                    {
                                        start_install(app, p.name, url);
                                    }
                                }
                                _ => {
                                    if ui.button(tr!("🌐 Página oficial")).clicked() {
                                        open_url(p.page);
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    });
                    if let Some((name, _)) = &app.cables.job {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(trf!("Instalando {name}… acepta el aviso de administrador y pulsa «Install Driver» en el instalador de VB-Audio."));
                        });
                    }
                    if let Some((name, code, out)) = &app.cables.last {
                        let (color, title) = match code {
                            0 => (pal.ok, trf!("{name}: instalador terminado. Reinicia Windows para que aparezcan los dispositivos nuevos.")),
                            2 => (pal.danger, trf!("{name}: la firma del instalador no es válida; no se ha ejecutado.")),
                            3 => (pal.warn, trf!("{name}: cancelado.")),
                            _ => (pal.danger, trf!("{name}: error al instalar.")),
                        };
                        ui.colored_label(color, title).on_hover_text(out.as_str());
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr!("Después de instalar: reinicia Windows, pon ambos extremos del cable a 48 kHz (AudioFlow lo avisa) y úsalos en el mezclador como salida de un bus («… Input») o como fuente de un canal («… Output»).")).weak().small());
                });
            app.cables.open = header.fully_open();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_engine::{DeviceKind, Direction, EndpointState};

    fn ep(name: &str, iface: &str) -> EndpointInfo {
        EndpointInfo {
            id: name.into(),
            name: format!("{name} ({iface})"),
            description: name.into(),
            interface_name: iface.into(),
            direction: Direction::Render,
            state: EndpointState::Active,
            kind: DeviceKind::Virtual,
            vendor: None,
            is_default: false,
            is_default_communications: false,
            mix_format: None,
        }
    }

    #[test]
    fn detects_installed_products() {
        let eps = [
            ep("CABLE Input", "VB-Audio Virtual Cable"),
            ep("CABLE-A Input", "VB-Audio Cable A"),
            ep("CABLE-B Input", "VB-Audio Cable B"),
            ep("Voicemeeter Input", "VB-Audio Voicemeeter VAIO"),
        ];
        let count = |n: &str| installed(&eps, PRODUCTS.iter().find(|p| p.name == n).expect("p"));
        assert_eq!(count("VB-CABLE"), 1);
        assert_eq!(count("VB-CABLE A+B"), 2);
        assert_eq!(count("VB-CABLE C+D"), 0);
        assert_eq!(count("Voicemeeter (Banana / Potato)"), 1);
        assert_eq!(count("Hi-Fi Cable"), 0);
    }
}
