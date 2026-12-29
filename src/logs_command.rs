//! The command line of `orcargo logs`.

use std::io::Write as _;
use std::process::ExitCode;

use clap::Args;
use orcargo::deploy::Server;
use orcargo::logs::{self, Event, Line, Names, Since, Wanted};

use crate::{in_color, open, Place};

#[derive(Args)]
pub(super) struct Options {
    /// Only these services of the Compose file; all of them when left out
    services: Vec<String>,
    #[command(flatten)]
    place: Place,
    /// The last lines of each service: 200, or all since the time of --since. With --find, the last matches
    #[arg(long, short = 'n', value_name = "NUMBER", value_parser = clap::value_parser!(u32).range(1..=10_000))]
    lines: Option<u32>,
    /// Only lines from this long ago on, such as 90s, 15m or 2h; `update` is when the last update began
    #[arg(long, value_name = "TIME")]
    since: Option<Since>,
    /// Only lines with these words, in capitals or not
    #[arg(long, value_name = "WORDS")]
    find: Option<String>,
    /// Also show this many lines before and after each match
    #[arg(long, value_name = "NUMBER", default_value_t = 0, requires = "find", conflicts_with = "follow",
        value_parser = clap::value_parser!(u32).range(0..=100))]
    around: u32,
    /// Go on with new lines until Ctrl-C, also when an update replaces a container
    #[arg(long)]
    follow: bool,
    /// From a laptop: the logs on the server of this environment
    #[arg(long)]
    server: bool,
    /// One JSON object for each line
    #[arg(long)]
    json: bool,
}

impl Options {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        let (stack, machine) = open(&self.place)?;
        let wanted = Wanted {
            services: self.services,
            lines: self.lines,
            since: self.since,
            find: self.find,
            around: self.around,
        };
        let mut writer = Writer {
            json: self.json,
            colour: in_color(),
            names: Names::default(),
            lines: 0,
        };
        if self.server {
            let server = Server::new(&stack, &machine, None)?;
            if self.follow {
                server.logs(&wanted, true, &mut |event| {
                    // The reader left: nothing here can end the program on the server but its own next word.
                    if !writer.event(&event) {
                        std::process::exit(0);
                    }
                })?;
            } else {
                let mut lines = Vec::new();
                server.logs(&wanted, false, &mut |event| match event {
                    Event::Line(line) => lines.push(line),
                    Event::Trouble(said) => eprintln!("{said}"),
                    Event::Quiet => {}
                })?;
                writer.all(&lines);
            }
        } else if self.follow {
            logs::follow(&stack, &machine, &wanted, &mut |event| writer.event(&event))?;
        } else {
            let read = logs::read(&stack, &machine, &wanted)?;
            writer.all(&read.lines);
            for name in read.cut {
                eprintln!("orcargo: only the last 10000 lines of {name} were read");
            }
        }
        if writer.lines == 0 && !self.json {
            eprintln!("orcargo: no line of a log fits what was asked");
        }
        Ok(ExitCode::SUCCESS)
    }
}

struct Writer {
    json: bool,
    colour: bool,
    names: Names,
    lines: usize,
}

impl Writer {
    fn all(&mut self, lines: &[Line]) {
        self.names.learn(lines);
        for line in lines {
            if !self.line(line) {
                return;
            }
        }
    }

    /// Whether somebody still reads.
    fn event(&mut self, event: &Event) -> bool {
        match event {
            Event::Line(line) => {
                self.names.learn([line]);
                self.line(line)
            }
            // An empty line is no JSON object, and tells whether the connection is still there.
            Event::Quiet => !self.json || writeln!(std::io::stdout()).is_ok(),
            Event::Trouble(said) => {
                eprintln!("orcargo: {said}");
                true
            }
        }
    }

    fn line(&mut self, line: &Line) -> bool {
        self.lines += 1;
        let text = if self.json {
            match serde_json::to_string(line) {
                Ok(text) => text,
                Err(error) => {
                    eprintln!("orcargo: cannot write a line: {error}");
                    return false;
                }
            }
        } else {
            self.names.shown(line, self.colour)
        };
        writeln!(std::io::stdout(), "{text}").is_ok()
    }
}
