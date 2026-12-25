use ampero::device::{self, Device, all_preset_indices};
use ampero::preset::{MODULES, parse_label};
use ampero::{logfile, protocol};
use anyhow::{Context, Result, bail};
use std::time::Instant;

const USAGE: &str = "\
ampero — cliente multiplataforma para o Hotone Ampero

USO:
  ampero ports                         lista portas MIDI
  ampero sync [--json ARQ]             lê nomes + todos os presets e mede o tempo
  ampero show P29-1                    lê um preset do banco de usuário
  ampero current                       lê o buffer de edição (preset atual)
  ampero dump [P29-1]                  bytes crus do preset (ou do buffer de edição) em hexa
  ampero global                        estado global (configurações) em hexa
  ampero diff                          compara o buffer de edição com o preset salvo (byte a byte)
  ampero info MOD NOME                 foto e descrição de um efeito (lidas da instalação do editor oficial)
  ampero select P29-1                  seleciona preset (CC0 + Program Change)
  ampero set MOD PARAM VALOR           altera parâmetro no buffer de edição (ex.: set AMP 0 20)
  ampero decode-log LOG [--json ARQ]   decodifica presets de um log do proxy winmm (offline)
  ampero switch MOD on|off             liga/desliga um bloco no buffer de edição
  ampero algo MOD CODIGO|NOME          troca o algoritmo de um bloco no buffer de edição
  ampero volume N                      volume do patch (0-99) no buffer de edição
  ampero tempo BPM                     tempo do patch (40-250) no buffer de edição
  ampero save P02-2 [NOME]             grava o buffer de edição no slot (use --bank)
  ampero algos MOD                     lista algoritmos de um módulo (JSON)
  ampero params MOD [CODIGO]           parâmetros de um algoritmo (padrão: o atual) (JSON)
  ampero raw HEX...                    envia mensagens cruas em hexa (uma por argumento)
  ampero monitor [SEGUNDOS]           mostra tudo que o aparelho envia (padrão: 60 s)
  ampero mcp [PORTA]                   ponte MCP (stdio) do Claude Desktop para a GUI aberta (padrão: 47800)

OPÇÕES:
  --port NOME   trecho do nome da porta MIDI (padrão: Ampero; se não houver, MP80 = Ampero One)
  --model M     ampero ou one (padrão: detecta pela resposta do aparelho)
  --bank N      banco para show/select (padrão: 1 = User Patches)";

struct Args {
    cmd: String,
    pos: Vec<String>,
    port: String,
    bank: u8,
    json: Option<String>,
}

fn parse_args() -> Result<Args> {
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        cmd: String::new(),
        pos: vec![],
        port: "Ampero".into(),
        bank: 1,
        json: None,
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--port" => a.port = it.next().context("--port precisa de valor")?,
            "--model" => {
                let m = it.next().context("--model precisa de valor")?;
                ampero::protocol::force_model(
                    ampero::protocol::Model::parse(&m)
                        .with_context(|| format!("modelo desconhecido: {m} (use ampero ou one)"))?,
                );
            }
            "--bank" => a.bank = it.next().context("--bank precisa de valor")?.parse()?,
            "--json" => a.json = Some(it.next().context("--json precisa de valor")?),
            "-h" | "--help" => a.cmd = "help".into(),
            _ if a.cmd.is_empty() => a.cmd = arg,
            _ => a.pos.push(arg),
        }
    }
    Ok(a)
}

fn preset_index(bank: u8, label: &str) -> Result<(u16, u8)> {
    let slot = parse_label(label)
        .with_context(|| format!("rótulo inválido: {label} (use P01-1 … P33-3)"))?;
    Ok((bank as u16 * 128 + slot as u16, slot))
}

fn module_index(module: &str) -> Result<usize> {
    MODULES
        .iter()
        .position(|m| m.eq_ignore_ascii_case(module))
        .with_context(|| format!("módulo inválido: {module} (use {})", MODULES.join(", ")))
}

fn write_json(path: &Option<String>, value: &impl serde::Serialize) -> Result<()> {
    if let Some(path) = path {
        std::fs::write(path, serde_json::to_string_pretty(value)?)?;
        eprintln!("salvo em {path}");
    }
    Ok(())
}

fn main() -> Result<()> {
    let a = parse_args()?;
    match a.cmd.as_str() {
        "mcp" => {
            let port = match a.pos.first() {
                Some(p) => p.parse().context("porta inválida")?,
                None => ampero::mcp::DEFAULT_PORT,
            };
            ampero::mcp::run_stdio_bridge(port)?;
        }
        "ports" => {
            let (ins, outs) = device::list_ports()?;
            println!("Entradas:");
            ins.iter().for_each(|n| println!("  {n}"));
            println!("Saídas:");
            outs.iter().for_each(|n| println!("  {n}"));
        }
        "sync" => {
            let mut dev = Device::open(&a.port)?;
            let t0 = Instant::now();
            dev.handshake(0)?;
            dev.global_state()?;
            let clones: Vec<_> = (0..11).map(|i| dev.name(0x05, i)).collect::<Result<_>>()?;
            let irs: Vec<_> = (0..20).map(|i| dev.name(0x07, i)).collect::<Result<_>>()?;
            let t_names = t0.elapsed();
            let mut presets = Vec::with_capacity(198);
            for idx in all_preset_indices() {
                presets.push(dev.read_preset(idx)?);
            }
            let total = t0.elapsed();
            for pr in &presets {
                println!(
                    "[{:3}] banco {} {} {}",
                    pr.index, pr.bank, pr.label, pr.name
                );
            }
            println!(
                "Capturas: {:?}",
                clones.iter().flatten().collect::<Vec<_>>()
            );
            println!("IRs:      {:?}", irs.iter().flatten().collect::<Vec<_>>());
            println!(
                "\n{} presets em {:.2} s (nomes {:.0} ms) — {} pedidos, {:.2} ms/pedido, {} notificações ignoradas",
                presets.len(),
                total.as_secs_f64(),
                t_names.as_secs_f64() * 1e3,
                dev.round_trips,
                total.as_secs_f64() * 1e3 / dev.round_trips as f64,
                dev.unsolicited
            );
            write_json(
                &a.json,
                &serde_json::json!({ "clones": clones, "user_irs": irs, "presets": presets }),
            )?;
        }
        "show" => {
            let label = a.pos.first().context("uso: ampero show P29-1")?;
            let (idx, _) = preset_index(a.bank, label)?;
            let mut dev = Device::open(&a.port)?;
            let t0 = Instant::now();
            let pr = dev.read_preset(idx)?;
            print!("{}", pr.summary());
            eprintln!("lido em {:.1} ms", t0.elapsed().as_secs_f64() * 1e3);
            write_json(&a.json, &pr)?;
        }
        "global" => {
            // estado global (resposta de `11 00 02 09 00`): os dados vêm em nibbles a partir do byte 13
            let mut dev = Device::open(&a.port)?;
            let resp = dev.global_state()?;
            let data = protocol::from_nibbles(&resp[13..resp.len() - 3]);
            println!("estado global: {} bytes", data.len());
            for (row, chunk) in data.chunks(16).enumerate() {
                let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                println!("{:03x}: {}", row * 16, hex.join(" "));
            }
        }
        "dump" => {
            // os 459 bytes crus em hexa, 16 por linha (sem argumento: o buffer de edição)
            let mut dev = Device::open(&a.port)?;
            let pr = match a.pos.first() {
                Some(label) => dev.read_preset(preset_index(a.bank, label)?.0)?,
                None => dev.read_edit_buffer()?,
            };
            println!("{} \"{}\"", pr.label, pr.name);
            for (row, chunk) in pr.raw.chunks(16).enumerate() {
                let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                println!("{:03x}: {}", row * 16, hex.join(" "));
            }
        }
        "current" => {
            let mut dev = Device::open(&a.port)?;
            let pr = dev.read_edit_buffer()?;
            print!("{}", pr.summary());
            write_json(&a.json, &pr)?;
        }
        "info" => {
            let [module, name] = a.pos.as_slice() else {
                bail!("uso: ampero info MOD NOME")
            };
            let res = ampero::resources::Resources::locate().context(
                "pasta Resource/Ampero do editor oficial não encontrada (defina AMPERO_RESOURCES)",
            )?;
            println!(
                "recursos: {} ({} descrições)",
                res.root.display(),
                res.description_count()
            );
            println!(
                "foto: {}",
                res.image_path(module, name)
                    .map_or("—".into(), |p| p.display().to_string())
            );
            println!(
                "
{}",
                res.description(module, name).unwrap_or("(sem descrição)")
            );
        }
        "diff" => {
            let mut dev = Device::open(&a.port)?;
            let cur = dev.read_edit_buffer()?;
            let saved = dev.read_preset(cur.index)?;
            println!(
                "buffer de edição vs salvo: banco {} {} \"{}\"",
                cur.bank, cur.label, cur.name
            );
            for (o, (b, s)) in cur.raw.iter().zip(&saved.raw).enumerate() {
                if b != s {
                    println!("  0x{o:03X}: salvo {s:02X} -> buffer {b:02X}");
                }
            }
        }
        "select" => {
            let label = a.pos.first().context("uso: ampero select P29-1")?;
            let (_, slot) = preset_index(a.bank, label)?;
            let mut dev = Device::open(&a.port)?;
            for msg in protocol::select_preset(a.bank, slot) {
                dev.send(&msg)?;
            }
            println!("selecionado banco {} {}", a.bank, label);
        }
        "set" => {
            let [module, param, value] = a.pos.as_slice() else {
                bail!("uso: ampero set MOD PARAM VALOR")
            };
            let k = MODULES
                .iter()
                .position(|m| m.eq_ignore_ascii_case(module))
                .with_context(|| {
                    format!("módulo inválido: {module} (use {})", MODULES.join(", "))
                })?;
            let (param, value): (u8, u16) = (param.parse()?, value.parse()?);
            let mut dev = Device::open(&a.port)?;
            let current = dev.read_edit_buffer()?;
            let block = &current.blocks[k];
            dev.send(&protocol::set_param(
                k as u8 + 1,
                block.algorithm,
                param,
                value,
            ))?;
            println!(
                "{} {} [{}] param {param}: {} -> {value}",
                block.module,
                block.algorithm_name.as_deref().unwrap_or("?"),
                current.label,
                block.params.get(param as usize).copied().unwrap_or(0)
            );
        }
        "switch" => {
            let [module, state] = a.pos.as_slice() else {
                bail!("uso: ampero switch MOD on|off")
            };
            let k = module_index(module)?;
            let on = match state.to_lowercase().as_str() {
                "on" | "1" => true,
                "off" | "0" => false,
                _ => bail!("use on ou off"),
            };
            let mut dev = Device::open(&a.port)?;
            dev.send(&protocol::block_switch(k, on))?;
            println!("{} {}", MODULES[k], if on { "ON" } else { "off" });
        }
        "algo" => {
            let [module, which] = a.pos.as_slice() else {
                bail!("uso: ampero algo MOD CODIGO|NOME")
            };
            let k = module_index(module)?;
            let code: u16 = match which.parse() {
                Ok(c) => c,
                Err(_) => {
                    ampero::params::find_by_name(MODULES[k], which)
                        .with_context(|| {
                            format!("algoritmo desconhecido em {}: {which}", MODULES[k])
                        })?
                        .0
                }
            };
            let name = ampero::params::algorithm(MODULES[k], code)
                .with_context(|| format!("código {code} não existe em {}", MODULES[k]))?
                .name
                .clone();
            let mut dev = Device::open(&a.port)?;
            let cur = dev.read_edit_buffer()?;
            // Ampero One (firmware V3.1): trocar o efeito de um bloco pela USB trava o aparelho
            // (audio.c:2944) se um quick knob aponta para o bloco. Então os knobs vão para outro
            // bloco, o efeito muda e eles voltam para o bloco (parâmetro 0, como faz o aparelho).
            let one = protocol::model() == protocol::Model::One;
            if one && cur.exp.iter().any(|e| e.target.module == Some(MODULES[k])) {
                bail!(
                    "uma atribuição do pedal de expressão aponta para {}: trocar o efeito pelo computador não foi testado no Ampero One; troque no aparelho",
                    MODULES[k]
                );
            }
            let knobs: Vec<u8> = if one {
                cur.quick_knobs
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.module == Some(MODULES[k]))
                    .map(|(i, _)| i as u8)
                    .collect()
            } else {
                vec![]
            };
            let park = if k == 7 { 8 } else { 7 }; // DLY, ou RVB quando o alvo é o DLY
            let pause = || std::thread::sleep(std::time::Duration::from_millis(150));
            for &q in &knobs {
                dev.send(&protocol::quick_knob(q, park, 0, 0))?;
                pause();
            }
            dev.send(&protocol::set_algorithm(k as u8 + 1, code))?;
            std::thread::sleep(std::time::Duration::from_millis(500));
            for &q in &knobs {
                dev.send(&protocol::quick_knob(q, k, code, 0))?;
                pause();
            }
            let after = dev.read_edit_buffer()?;
            if after.blocks[k].algorithm != code {
                bail!(
                    "o aparelho não aplicou a troca ({} ainda é {})",
                    MODULES[k],
                    after.blocks[k].algorithm
                );
            }
            println!(
                "{} -> [{code}] {name}{}",
                MODULES[k],
                if knobs.is_empty() {
                    String::new()
                } else {
                    format!(
                        " (quick knobs {:?} reapontados para o parâmetro 0)",
                        knobs.iter().map(|q| q + 1).collect::<Vec<_>>()
                    )
                }
            );
        }
        "volume" => {
            let v: u16 = a.pos.first().context("uso: ampero volume N")?.parse()?;
            let mut dev = Device::open(&a.port)?;
            dev.send(&protocol::patch_volume(v))?;
            println!("volume {}", v.min(protocol::VOLUME_MAX));
        }
        "tempo" => {
            let v: u16 = a.pos.first().context("uso: ampero tempo BPM")?.parse()?;
            let mut dev = Device::open(&a.port)?;
            for m in protocol::patch_tempo(v) {
                dev.send(&m)?;
            }
            println!(
                "tempo {}",
                v.clamp(protocol::TEMPO_MIN, protocol::TEMPO_MAX)
            );
        }
        "save" => {
            let label = a.pos.first().context("uso: ampero save P02-2 [NOME]")?;
            let (_, slot) = preset_index(a.bank, label)?;
            let mut dev = Device::open(&a.port)?;
            let name = match a.pos.get(1) {
                Some(n) => n.clone(),
                None => dev.read_edit_buffer()?.name,
            };
            dev.send(&protocol::save_preset(a.bank, slot))?;
            std::thread::sleep(std::time::Duration::from_millis(300));
            dev.send(&protocol::preset_name(a.bank, slot, &name))?;
            println!("gravado banco {} {} \"{}\"", a.bank, label, name);
        }
        "algos" => {
            let module = a.pos.first().context("uso: ampero algos MOD")?;
            let k = module_index(module)?;
            let list: Vec<_> = ampero::params::algorithms_of(MODULES[k])
                .into_iter()
                .map(|(c, n)| serde_json::json!({"code": c, "name": n}))
                .collect();
            println!("{}", serde_json::to_string(&list)?);
        }
        "params" => {
            let module = a.pos.first().context("uso: ampero params MOD [CODIGO]")?;
            let k = module_index(module)?;
            let (code, current) = match a.pos.get(1) {
                Some(c) => (c.parse::<u16>()?, None),
                None => {
                    let mut dev = Device::open(&a.port)?;
                    let b = dev.read_edit_buffer()?.blocks[k].clone();
                    (b.algorithm, Some(b.params))
                }
            };
            let meta = ampero::params::algorithm(MODULES[k], code)
                .with_context(|| format!("código {code} não existe em {}", MODULES[k]))?;
            let params: Vec<_> = meta.params.iter().map(|p| serde_json::json!({
                "index": p.index, "name": p.name, "kind": format!("{:?}", p.kind).to_lowercase(),
                "min": p.min, "max": p.max, "display_min": p.display_min, "display_max": p.display_max,
                "default": p.default, "options": p.options,
                "current": current.as_ref().and_then(|c| c.get(p.index)).copied(),
            })).collect();
            println!(
                "{}",
                serde_json::to_string(
                    &serde_json::json!({"module": MODULES[k], "code": code, "name": meta.name, "params": params})
                )?
            );
        }
        "raw" => {
            // cada argumento é uma mensagem em hexa, ex.: "F0 21 ... F7" ou "F02125...F7"
            let mut dev = Device::open(&a.port)?;
            for m in &a.pos {
                let hex: String = m.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
                    .collect::<Result<Vec<u8>, _>>()
                    .context("hex inválido")?;
                dev.send(&bytes)?;
                println!("enviado {}", device::hex(&bytes));
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        "monitor" => {
            let secs: u64 = a.pos.first().map(|s| s.parse()).transpose()?.unwrap_or(60);
            let mut dev = Device::open(&a.port)?;
            let t0 = Instant::now();
            let end = t0 + std::time::Duration::from_secs(secs);
            eprintln!("monitorando por {secs} s… mexa na pedaleira");
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                if let Some(msg) = dev.recv(left) {
                    println!(
                        "{:9.3} {:3}: {}",
                        t0.elapsed().as_secs_f64(),
                        msg.len(),
                        device::hex(&msg)
                    );
                }
            }
        }
        "decode-log" => {
            let path = a.pos.first().context("uso: ampero decode-log LOG")?;
            let presets = logfile::presets_from_log(&std::fs::read_to_string(path)?)?;
            for pr in &presets {
                print!("{}", pr.summary());
            }
            eprintln!("{} presets decodificados", presets.len());
            write_json(&a.json, &presets)?;
        }
        _ => println!("{USAGE}"),
    }
    Ok(())
}
