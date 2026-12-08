use std::env;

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
        listen: String::new(),
        proxy_listen: String::new(),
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
    let missing = [
        ("--listen", o.listen.is_empty()),
        ("--proxy-listen", o.proxy_listen.is_empty()),
        ("--project", o.project.is_empty()),
    ];
    match missing.iter().find(|(_, empty)| *empty) {
        Some((flag, _)) => Err(format!("{flag} is needed")),
        None => Ok(o),
    }
}

#[cfg(test)]
mod tests;
