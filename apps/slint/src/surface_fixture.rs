use crate::{Chat, Room, transcript};
use std::rc::Rc;
pub fn load(ui: &Chat) {
    ui.set_ready(true);
    ui.set_status("".into());
    ui.set_connected(true);
    ui.set_writable(true);
    // Exercise the same navigation, selection and drawing tree with no
    // service calls, real projects, uploads, or writes to a user's history.
    ui.on_device_action(|_, _, _| {});
    ui.on_theme(|_| {});
    ui.set_active(21);
    let room = Room {
        id: 21,
        title: "物理光学 · 双缝干涉".into(),
        folder: "inbox".into(),
        ..Default::default()
    };
    let section = Room {
        kind: 4,
        ..Default::default()
    };
    ui.set_rooms(Rc::new(slint::VecModel::from(vec![section, room])).into());
    ui.set_title_text("物理光学 · 双缝干涉".into());

    let mut q =
        transcript::styled_blocks("如果把双缝间距减半，屏上的亮纹会怎么变？", false).remove(0);
    q.mine = true;
    q.anchor = "1/0".into();
    let mut turns = vec![transcript::turn(q, vec![])];
    for row in transcript::styled_blocks(
        r"**相邻亮纹间距会变成原来的两倍。**

在近轴条件下，条纹间距为 $\Delta x=\frac{\lambda L}{d}$。波长和屏距不变时，两条缝越近，相邻亮纹就越远。

### 代入一组数据

取波长 $\lambda=600\,\mathrm{nm}$，屏距 $L=1.5\,\mathrm{m}$。

- 双缝间距为 0.30 毫米时，亮纹间距为 3 毫米。
- 双缝间距减为 0.15 毫米时，亮纹间距为 6 毫米。

可以在屏上标出中央亮纹，再比较它到第一条亮纹的距离。",
        false,
    ) {
        turns.push(transcript::turn(row, vec![]));
    }
    ui.set_messages(Rc::new(slint::VecModel::from(turns)).into());
}
