#[path="../../../apps/slint/src/platform/fonts.rs"]
mod shared_fonts;
slint::slint! { #[edition = "1.19"] import { Lab, Message, Pick, Run, Equation, Turn, CodeBand, LayoutResult } from "src/lab.slint"; export {Lab,Message,Pick,Run,Equation,Turn,CodeBand, LayoutResult} }

type ReaderWindow = Lab;
#[path = "../../../apps/slint/src/flow.rs"]
mod flow;
#[path = "../../../apps/slint/src/inline.rs"]
mod inline;
#[path = "../../../apps/slint/src/render.rs"]
mod render;
#[path = "../../../apps/slint/src/rich.rs"]
mod rich;
#[path = "../../../apps/slint/src/transcript.rs"]
mod transcript;
mod selection {
    include!("../../../apps/slint/src/selection.rs");
    include!("selection_checks.rs");
}
fn install_flow(ui: &Lab) {
    ui.on_math_label(|s| {
        render::formula(&s)
            .map(flow::trim_formula)
            .unwrap_or_default()
    });
    ui.on_derivation(|f| Rc::new(VecModel::from(crate::lens_steps(f))).into());
    flow::install(ui);
}
#[cfg(not(target_os = "android"))]
use slint::Model;
use slint::VecModel;
use std::rc::Rc;
fn message(mine: bool, body: &str) -> Message {
    Message {
        mine,
        body: body.into(),
        ..Default::default()
    }
}
fn parse(src: &str) -> Vec<Message> {
    transcript::styled_blocks(src, true)
}
// Role markers delimit messages even when two consecutive turns have the same author.
fn turns(rows: Vec<Message>) -> slint::ModelRc<Turn> {
    let mut result = vec![];
    let mut it = rows.into_iter().peekable();
    while let Some(first) = it.next() {
        if first.kind == "role" {
            continue;
        }
        let mut rest = vec![];
        if first.mine {
            while it.peek().is_some_and(|r| r.mine && r.kind != "role") {
                rest.push(it.next().unwrap());
            }
        }
        result.push(transcript::turn(first, rest));
    }
    Rc::new(VecModel::from(result)).into()
}

fn lens_steps(f: i32) -> Vec<Message> {
    let angle = -5000.0 / f as f64;
    parse(&format!(
        r"在空气中，设双凸薄透镜的折射率 $n=1.5$，两面曲率半径分别为 $R$ 和 $-R$。把它们代入制镜公式，得到

$$
\frac{{1}}{{f}}=\frac{{2(n-1)}}{{R}}=\frac{{1}}{{R}}
$$

因此当前 $R=f={f}\,\mathrm{{mm}}$。取入射高度 $y=5\,\mathrm{{mm}}$，出射角 $\alpha\simeq-y/f={angle:.1}\,\mathrm{{mrad}}$。负号表示向下偏折。"
    ))
}
