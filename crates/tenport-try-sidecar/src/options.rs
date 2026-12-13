use std::env;

const DEFAULT_PROXY_LISTEN: &str = "0.0.0.0:7700";
const DEFAULT_LISTEN: &str = "0.0.0.0:7701";

pub struct Options {
    pub listen: String,
    pub proxy_listen: String,
    pub project: String,
    pub database: Option<String>,
}

pub fn options() -> Result<Options, String> {
    parse(env::args().skip(1))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        listen: DEFAULT_LISTEN.to_string(),
        proxy_listen: DEFAULT_PROXY_LISTEN.to_string(),
        project: String::new(),
        database: None,
    };
    let mut args = args;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--listen" => o.listen = value,
            "--proxy-listen" => o.proxy_listen = value,
            "--project" => o.project = value,
            "--database" => o.database = Some(value),
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    if o.project.is_empty() {
        return Err("--project is needed".to_string());
    }
    Ok(o)
}

#[cfg(test)]
mod tests;
