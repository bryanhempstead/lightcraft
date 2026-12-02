//! `bank_render <out-dir> <raw> <name>=<sidecar.xmp>…`: decode one raw once and render it with every
//! sidecar, to `<out-dir>/<name>.f32` as `oracle_render` writes them (linear ProPhoto float, `[w, h]` u32 then
//! w·h·3 f32). The sweep tool of the Camera Raw reference bank (`tools/lr-compare/oracle/bank_sweep.py`);
//! `ORACLE_SIZE` is the long edge (1536 like the bank), CPU unless `LIGHTCRAFT_GPU` is set.
use lightcraft_pipeline::{OutputDepth, OutputSpace, RenderRequest};
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (out, rest) = args.split_first().ok_or("usage: bank_render <out-dir> <raw> <name>=<sidecar.xmp>…")?;
    let (file, items) = rest.split_first().ok_or("no raw")?;
    std::fs::create_dir_all(out)?;
    let bytes = std::fs::read(file)?;
    let (img, info) = lightcraft_engine::files::load_bytes(&bytes, usize::MAX)?;
    let aspect = img.width as f64 / img.height.max(1) as f64;
    let edge = std::env::var("ORACLE_SIZE").ok().and_then(|v| v.parse::<usize>().ok());
    let (w, h) = match edge {
        Some(e) if img.width.max(img.height) > e => {
            let k = e as f64 / img.width.max(img.height) as f64;
            ((img.width as f64 * k).round() as usize, (img.height as f64 * k).round() as usize)
        }
        _ => (img.width, img.height),
    };
    let img = std::sync::Arc::new(img);
    for item in items {
        let Some((name, xmp_path)) = item.split_once('=') else { continue };
        let xmp = std::fs::read_to_string(xmp_path)?;
        let data = lightcraft_meta::parse_xmp(&xmp).map_err(|e| e.to_string())?;
        let (partial, _) = lightcraft_engine::crs::to_partial_report(&data.properties, Some(&data.values), Some(true), aspect);
        let s = lightcraft_develop::apply_partial(&lightcraft_develop::DevelopSettings::default(), &partial, 1.0);
        let req = RenderRequest { space: OutputSpace::ProPhoto, depth: OutputDepth::F32Linear, ..RenderRequest::fit(w, h) };
        let r = lightcraft_pipeline::render(&img, &info, &s, &req);
        let Some(deep) = r.deep else { return Err("no deep render".into()) };
        let lightcraft_pipeline::output::DeepSamples::F32(v) = deep.samples else { return Err("not float".into()) };
        let mut o = std::io::BufWriter::new(std::fs::File::create(format!("{out}/{name}.f32"))?);
        o.write_all(&(deep.width as u32).to_le_bytes())?;
        o.write_all(&(deep.height as u32).to_le_bytes())?;
        for x in v {
            o.write_all(&x.to_le_bytes())?;
        }
    }
    Ok(())
}
