//! Onglet « Requête visuelle » : canevas style Access, grille QBE,
//! liaisons et sous-onglets Données / SQL.
use eframe::egui;
use super::super::{
    export_csv, format_criteria, split_qualified, App, CvJoin, IfSelected, JoinKind, JoinPayload, TablePayload, VqView, show_error, show_result_scroll,
};

impl App {
    pub(crate) fn ui_visual(&mut self, ctx: &egui::Context) {
        if self.db.is_none() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.weak("Ouvrez d'abord une base de données.");
                });
            });
            return;
        }

        // ---------------- Liste des tables (droite) ----------------
        // Liste des tables à gauche, identique à celle de l'onglet Données
        egui::SidePanel::left("vq_tables")
            .resizable(true)
            .min_width(170.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.heading("  Tables");
                if ui.button("Actualiser").clicked() {
                    self.refresh_tables();
                    self.table_dirty = true;
                }
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for t in self.tables.clone() {
                        let selected = self.canvas.iter().any(|c| c.name == t.name);
                        let resp = self.table_list_row(ui, &t, selected);
                        if resp.drag_started() {
                            egui::DragAndDrop::set_payload(ctx, TablePayload(t.name.clone()));
                        }
                        if resp.clicked() {
                            self.add_table_to_canvas(&t.name);
                        }
                    }
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            // Barre d'outils
            ui.horizontal(|ui| {
                ui.heading("Requête visuelle");
                // Bascule Visuel / Données / SQL (comme les onglets du haut)
                for (v, name) in [
                    (VqView::Visuel, "Visuel"),
                    (VqView::Donnees, "Données"),
                    (VqView::Sql, "SQL"),
                ] {
                    let b = ui.add(egui::Button::new(name).if_selected(self.vq_view == v));
                    if b.clicked() {
                        self.vq_view = v;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Vider le canevas").clicked() {
                        self.canvas.clear();
                        self.joins.clear();
                        self.selected_join = None;
                        self.vq_filters.clear();
                        self.vq_group.clear();
                        self.vq_order = None;
                        self.vq_res = None;
                    }
                    ui.label(format!(
                        "{} table(s) · {} liaison(s)",
                        self.canvas.len(),
                        self.joins.len()
                    ));
                });
            });
            ui.separator();

            if self.vq_view == VqView::Visuel {
            // ---------------- Canevas ----------------
            let (crect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 300.0), egui::Sense::hover());
            ui.painter_at(crect).rect_filled(crect, 6.0, egui::Color32::from_rgb(22, 24, 28));

            let pointer = ctx.input(|i| i.pointer.interact_pos());
            let released = ctx.input(|i| i.pointer.any_released());

            // Peintre au-dessus des fenêtres : traits de liaison + fantôme
            let ov = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("cv_overlay"),
            ));

            let mut col_rects: Vec<((String, String), egui::Rect)> = Vec::new();
            let mut removed_table: Option<String> = None;
            let mut remove_join: Option<usize> = None;

            // Boîtes de tables = vraies fenêtres egui, déplaçables par leur barre de titre
            for t in &mut self.canvas {
                let win_id = egui::Id::new(("cv_win", t.name.clone()));
                let mut open = true;
                egui::Window::new(t.name.clone())
                    .id(win_id)
                    .open(&mut open)
                    .default_pos(crect.min + t.pos)
                    .default_width(230.0)
                    .min_width(170.0)
                    .collapsible(false)
                    .resizable(false)
                    .frame(
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(40, 44, 52))
                            .corner_radius(6.0)
                            .inner_margin(8.0)
                            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(70, 78, 90))),
                    )
                    .show(ctx, |ui| {
                        // Colonnes dans une zone défilante : les grandes tables
                        // ne débordent plus du canevas. Style Access : corps blanc,
                        // colonnes en texte sombre, cliquer sur une colonne la
                        // sélectionne, la faire glisser crée une liaison.
                        egui::ScrollArea::vertical()
                            .id_salt(win_id.with("cols"))
                            .max_height(200.0)
                            .show(ui, |ui| {
                                // Largeur de contenu fixe : traits et zones de
                                // liaison uniformes, dans les limites de la boîte
                                ui.set_min_width(210.0);
                                // Ligne "*" : toutes les colonnes
                                let all_on = t.checked.iter().all(|&b| b);
                                let star = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new("*")
                                            .monospace()
                                            .strong()
                                            .color(if all_on {
                                                egui::Color32::from_rgb(20, 20, 25)
                                            } else {
                                                egui::Color32::from_rgb(110, 115, 125)
                                            })
                                            .size(12.0),
                                    )
                                    .sense(egui::Sense::click())
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                );
                                if star.clicked() {
                                    let v = !all_on;
                                    t.checked.iter_mut().for_each(|b| *b = v);
                                }
                                let sr = star.rect;
                                let sr_right = ui.min_rect().right().max(sr.right());
                                ui.painter().hline(
                                    sr.left()..=sr_right,
                                    sr.bottom(),
                                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(225, 227, 232)),
                                );
                                for (i, c) in t.cols.clone().into_iter().enumerate() {
                                    // Case à cocher + nom de colonne, aligné à gauche
                                    let row = ui.horizontal(|ui| {
                                        let mut on = t.checked[i];
                                        if ui.checkbox(&mut on, "").changed() {
                                            t.checked[i] = on;
                                        }
                                        let lab = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(c.clone())
                                                    .monospace()
                                                    .strong()
                                                    .color(if t.checked[i] {
                                                        egui::Color32::from_rgb(20, 20, 25)
                                                    } else {
                                                        egui::Color32::from_rgb(110, 115, 125)
                                                    })
                                                    .size(12.0),
                                            )
                                            .sense(egui::Sense::click_and_drag())
                                            .wrap_mode(egui::TextWrapMode::Truncate),
                                        );
                                        if lab.drag_started() {
                                            egui::DragAndDrop::set_payload(
                                                ctx,
                                                JoinPayload { table: t.name.clone(), col: c.clone() },
                                            );
                                        }
                                        if lab.clicked() {
                                            t.checked[i] = !t.checked[i];
                                        }
                                        lab.on_hover_cursor(egui::CursorIcon::Crosshair);
                                    });
                                    // occuper toute la largeur de la BOÎTE (pas du
                                    // canevas) pour les liaisons et le dépôt
                                    let mut lr = row.response.rect;
                                    lr.max.x = lr.max.x.max(ui.min_rect().right());
                                    // fin de ligne fine, comme dans Access
                                    ui.painter().hline(
                                        lr.left()..=lr.right(),
                                        lr.bottom(),
                                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(225, 227, 232)),
                                    );
                                    // rect complet de la ligne pour les liaisons et le dépôt
                                    col_rects.push(((t.name.clone(), c.clone()), lr));
                                }
                            });
                    });
                if !open {
                    removed_table = Some(t.name.clone());
                }
            }

            // Synchroniser les positions des boîtes depuis les fenêtres
            for t in &mut self.canvas {
                let win_id = egui::Id::new(("cv_win", t.name.clone()));
                if let Some(rect) = ctx.memory(|m| m.area_rect(win_id)) {
                    t.pos = rect.min - crect.min;
                }
            }

            // Liaisons existantes (cliquer sur un trait pour le sélectionner)
            if let Some(p) = pointer {
                if p.y < crect.top() {
                    self.selected_join = None;
                }
            }
            for (ji, j) in self.joins.iter().enumerate() {
                let ra = col_rects.iter().find(|(k, _)| *k == j.a).map(|(_, r)| *r);
                let rb = col_rects.iter().find(|(k, _)| *k == j.b).map(|(_, r)| *r);
                if let (Some(ra), Some(rb)) = (ra, rb) {
                    let ca = ra.center();
                    let cb = rb.center();
                    // Extrémités sur le bord extérieur de la colonne, côté l'autre table
                    let (pa, pb) = if ca.x <= cb.x {
                        (egui::pos2(ra.right(), ca.y), egui::pos2(rb.left(), cb.y))
                    } else {
                        (egui::pos2(ra.left(), ca.y), egui::pos2(rb.right(), cb.y))
                    };
                    let sel = self.selected_join == Some(ji);
                    let base = match j.kind {
                        JoinKind::Interne => egui::Color32::from_rgb(120, 180, 240),
                        JoinKind::Gauche => egui::Color32::from_rgb(110, 200, 140),
                        JoinKind::Droite => egui::Color32::from_rgb(250, 170, 100),
                    };
                    let (col, w) = if sel {
                        (egui::Color32::from_rgb(250, 190, 90), 3.0_f32)
                    } else {
                        (base, 2.0_f32)
                    };
                    ov.line_segment([pa, pb], egui::Stroke::new(w, col));
                    for c in [pa, pb] {
                        ov.circle_filled(c, if sel { 5.0 } else { 3.5 }, col);
                    }
                    // Flèche côté « tous les enregistrements » (jointure externe)
                    let arrow = match j.kind {
                        JoinKind::Gauche => Some(pb),
                        JoinKind::Droite => Some(pa),
                        JoinKind::Interne => None,
                    };
                    if let Some(tip) = arrow {
                        let from = if tip == pb { pa } else { pb };
                        let dir = (tip - from).normalized() * 9.0;
                        let perp = egui::vec2(-dir.y, dir.x) * 0.5;
                        let back = tip - dir;
                        ov.add(egui::Shape::convex_polygon(
                            vec![tip, back + perp, back - perp],
                            col,
                            egui::Stroke::NONE,
                        ));
                    }
                    let mid = (pa.to_vec2() + pb.to_vec2()).to_pos2() / 2.0;
                    ov.text(
                        mid,
                        egui::Align2::CENTER_CENTER,
                        "×",
                        egui::FontId::proportional(10.0),
                        egui::Color32::from_rgb(255, 160, 160),
                    );
                    // Zone cliquable autour du trait entier + sur le ×
                    let (x0, x1) = if pa.x <= pb.x { (pa.x, pb.x) } else { (pb.x, pa.x) };
                    let (y0, y1) = if pa.y <= pb.y { (pa.y, pb.y) } else { (pb.y, pa.y) };
                    let hit = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
                        .expand(6.0);
                    let jres = ui.interact(hit, egui::Id::new(("cv_join", ji)), egui::Sense::click());
                    if jres.clicked() {
                        self.selected_join = if sel { None } else { Some(ji) };
                    }
                    if jres.secondary_clicked() {
                        self.selected_join = Some(ji);
                        self.join_menu = Some((ji, ctx.input(|i| i.pointer.interact_pos().unwrap_or(mid))));
                    }
                    let mres = ui.interact(
                        egui::Rect::from_center_size(mid, egui::vec2(14.0, 14.0)),
                        egui::Id::new(("cv_jx", ji)),
                        egui::Sense::click(),
                    );
                    if mres.clicked() {
                        remove_join = Some(ji);
                    }
                }
            }
            // Menu contextuel sur une liaison (clic droit) : type + suppression
            if let Some((ji, mpos)) = self.join_menu {
                // Couche invisible plein écran pour fermer le menu au clic ailleurs
                egui::Area::new(egui::Id::new("join_menu_bg"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(egui::pos2(0.0, 0.0))
                    .show(ctx, |ui| {
                        let full = ui.available_rect_before_wrap();
                        let r = ui
                            .allocate_rect(full, egui::Sense::click())
                            .on_hover_cursor(egui::CursorIcon::Default);
                        if r.clicked() || r.secondary_clicked() {
                            self.join_menu = None;
                        }
                    });
                egui::Area::new(egui::Id::new("join_menu"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(mpos)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_min_width(190.0);
                            ui.weak("Type de liaison");
                            ui.separator();
                            let mut act = None;
                            for (k, name) in [
                                (JoinKind::Interne, "Correspondances uniquement"),
                                (JoinKind::Gauche, "Tous de « gauche »"),
                                (JoinKind::Droite, "Tous de « droite »"),
                            ] {
                                if ui
                                    .add(
                                        egui::Button::new(name)
                                            .if_selected(self.joins.get(ji).map(|j| j.kind) == Some(k)),
                                    )
                                    .clicked()
                                {
                                    act = Some(k);
                                }
                            }
                            ui.separator();
                            if ui.button("Supprimer la liaison").clicked() {
                                remove_join = Some(ji);
                                self.join_menu = None;
                            }
                            if let (Some(k), Some(j)) = (act, self.joins.get_mut(ji)) {
                                j.kind = k;
                                self.join_menu = None;
                            }
                        });
                    });
            }

            if let Some(ji) = remove_join {
                if ji < self.joins.len() {
                    self.joins.remove(ji);
                }
                self.selected_join = None;
            }

            if let Some(name) = removed_table {
                self.canvas.retain(|t| t.name != name);
                self.joins.retain(|j| j.a.0 != name && j.b.0 != name);
                self.selected_join = None;
            }

            // Dépôts (relâchement du pointeur). Important : vérifier le type AVANT
            // take_payload, qui efface le payload même si le downcast échoue.
            if released {
                if egui::DragAndDrop::has_payload_of_type::<JoinPayload>(ctx) {
                    let pay = egui::DragAndDrop::take_payload::<JoinPayload>(ctx).unwrap();
                    if let Some(pos) = pointer {
                        if let Some(((t, c), _)) = col_rects.iter().find(|(_, r)| r.contains(pos)) {
                            if t != &pay.table && !self.joins.iter().any(|j| {
                                (j.a.0 == pay.table && j.a.1 == pay.col && j.b.0 == *t && j.b.1 == *c)
                                    || (j.b.0 == pay.table && j.b.1 == pay.col && j.a.0 == *t && j.a.1 == *c)
                            }) {
                                self.joins.push(CvJoin {
                                    a: (pay.table.clone(), pay.col.clone()),
                                    b: (t.clone(), c.clone()),
                                    kind: JoinKind::Interne,
                                });
                                self.status = format!("Liaison {} → {} créée.", pay.col, c);
                            }
                        }
                    }
                } else if egui::DragAndDrop::has_payload_of_type::<TablePayload>(ctx) {
                    let pay = egui::DragAndDrop::take_payload::<TablePayload>(ctx).unwrap();
                    if let Some(pos) = pointer {
                        if crect.contains(pos) {
                            self.add_table_to_canvas_at(
                                &pay.0,
                                Some(pos - crect.min - egui::vec2(95.0, 14.0)),
                            );
                        }
                    }
                }
            }

            // Liaison en cours de tracé
            if let Some(src) = egui::DragAndDrop::payload::<JoinPayload>(ctx) {
                if let Some(pos) = pointer {
                    if let Some((_, r)) = col_rects
                        .iter()
                        .find(|((t, c), _)| *t == src.table && *c == src.col)
                    {
                        ov.line_segment(
                            [r.center(), pos],
                            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(120, 180, 240)),
                        );
                    }
                    if let Some((_, r)) = col_rects.iter().find(|(_, r)| r.contains(pos)) {
                        ov.rect_stroke(
                            *r,
                            3.0,
                            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(150, 220, 150)),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
            }

            // Fantôme de la table suivie pendant le glissement
            if let Some(pg) = egui::DragAndDrop::payload::<TablePayload>(ctx) {
                let over_canvas = pointer.map(|pp| crect.contains(pp)).unwrap_or(false);
                if over_canvas {
                    ov.rect_stroke(
                        crect,
                        6.0,
                        egui::Stroke::new(2.5_f32, egui::Color32::from_rgb(120, 180, 240)),
                        egui::StrokeKind::Inside,
                    );
                }
                if let Some(pp) = pointer {
                    let fill = if over_canvas {
                        egui::Color32::from_rgba_unmultiplied(45, 130, 90, 160)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(45, 95, 140, 130)
                    };
                    let ghost = egui::Rect::from_center_size(pp, egui::vec2(160.0, 30.0));
                    ov.rect_filled(ghost, 5.0, fill);
                    ov.text(
                        ghost.center(),
                        egui::Align2::CENTER_CENTER,
                        pg.0.clone(),
                        egui::FontId::proportional(13.0),
                        egui::Color32::WHITE,
                    );
                    ov.text(
                        ghost.center() + egui::vec2(0.0, -12.0),
                        egui::Align2::CENTER_CENTER,
                        if over_canvas { "Relâchez pour déposer la table" } else { "Déposez sur le canevas" },
                        egui::FontId::proportional(11.0),
                        egui::Color32::from_rgb(200, 220, 255),
                    );
                }
            }

            if self.canvas.is_empty() {
                ui.painter_at(crect).text(
                    crect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Glissez une table depuis la liste de droite",
                    egui::FontId::proportional(17.0),
                    egui::Color32::from_rgb(120, 125, 135),
                );
            }

            // ---------------- Éditeur de la liaison sélectionnée ----------------
            if let Some(ji) = self.selected_join {
                if ji < self.joins.len() {
                    let opts: Vec<(String, String)> = self
                        .canvas
                        .iter()
                        .flat_map(|t| t.cols.iter().map(move |c| (t.name.clone(), c.clone())))
                        .map(|(tn, c)| (format!("{tn}.{c}"), format!("{tn}.{c}")))
                        .collect();
                    let mut a = format!("{}.{}", self.joins[ji].a.0, self.joins[ji].a.1);
                    let mut b = format!("{}.{}", self.joins[ji].b.0, self.joins[ji].b.1);
                    let mut del = false;
                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong(format!("Liaison {} :", ji + 1));
                            egui::ComboBox::from_id_salt(format!("cv_edit_a_{ji}"))
                                .selected_text(a.clone())
                                .width(190.0)
                                .show_ui(ui, |ui| {
                                    for (v, label) in &opts {
                                        ui.selectable_value(&mut a, v.clone(), label);
                                    }
                                });
                            ui.label("\u{2194}");
                            egui::ComboBox::from_id_salt(format!("cv_edit_b_{ji}"))
                                .selected_text(b.clone())
                                .width(190.0)
                                .show_ui(ui, |ui| {
                                    for (v, label) in &opts {
                                        ui.selectable_value(&mut b, v.clone(), label);
                                    }
                                });
                            if ui.button("Supprimer cette liaison").clicked() {
                                del = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Type de liaison :");
                            egui::ComboBox::from_id_salt(format!("cv_edit_kind_{ji}"))
                                .selected_text(self.joins[ji].kind.label())
                                .show_ui(ui, |ui| {
                                    for k in JoinKind::ALL {
                                        ui.selectable_value(
                                            &mut self.joins[ji].kind,
                                            k,
                                            k.label(),
                                        );
                                    }
                                });
                            ui.weak("(flèche = côté « tous les enregistrements »)");
                        });
                    });
                    let (at, ac) = split_qualified(&a);
                    let (bt, bc) = split_qualified(&b);
                    if let Some(j) = self.joins.get_mut(ji) {
                        j.a = (at, ac);
                        j.b = (bt, bc);
                    }
                    if del {
                        self.joins.remove(ji);
                        self.selected_join = None;
                    }
                }
            }

            // ---------------- Grille de requête (style Access) ----------------
            ui.add_space(8.0);
            ui.group(|ui| {
                ui.heading("Grille de requête");
                // Champs affichés : une colonne de grille par champ
                let mut fields: Vec<(String, String)> = Vec::new();
                for t in &self.canvas {
                    for (c, on) in t.cols.iter().zip(&t.checked) {
                        if *on {
                            fields.push((t.name.clone(), c.clone()));
                        }
                    }
                }
                if fields.is_empty() {
                    ui.weak("Cochez des colonnes sur les tables du canevas pour les afficher ici.");
                } else {
                    let mut crit_changed = false;
                    egui::ScrollArea::both()
                        .id_salt("qbe_grid")
                        .show(ui, |ui| {
                            egui::Grid::new("qbe")
                                .spacing([14.0, 4.0])
                                .show(ui, |ui| {
                                    // Champ
                                    ui.strong("Champ :");
                                    for (_, c) in &fields {
                                        ui.label(c.clone());
                                    }
                                    ui.end_row();
                                    // Table
                                    ui.strong("Table :");
                                    for (tn, _) in &fields {
                                        ui.label(tn.clone());
                                    }
                                    ui.end_row();
                                    // Tri
                                    ui.strong("Tri :");
                                    for (tn, c) in &fields {
                                        let key = format!("{tn}.{c}");
                                        let is_order =
                                            self.vq_order.as_deref() == Some(key.as_str());
                                        let cur = if is_order {
                                            if self.vq_asc { "Croissant" } else { "Décroissant" }
                                        } else {
                                            "—"
                                        };
                                        let mut choice = cur.to_string();
                                        egui::ComboBox::from_id_salt(format!("qbe_tri_{key}"))
                                            .selected_text(cur)
                                            .width(100.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut choice,
                                                    "—".to_string(),
                                                    "—",
                                                );
                                                ui.selectable_value(
                                                    &mut choice,
                                                    "Croissant".to_string(),
                                                    "Croissant",
                                                );
                                                ui.selectable_value(
                                                    &mut choice,
                                                    "Décroissant".to_string(),
                                                    "Décroissant",
                                                );
                                            });
                                        if choice != cur {
                                            match choice.as_str() {
                                                "— " | "—" => {
                                                    if is_order {
                                                        self.vq_order = None;
                                                    }
                                                }
                                                "Croissant" => {
                                                    self.vq_order = Some(key.clone());
                                                    self.vq_asc = true;
                                                }
                                                "Décroissant" => {
                                                    self.vq_order = Some(key.clone());
                                                    self.vq_asc = false;
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                    ui.end_row();
                                    // Afficher
                                    ui.strong("Afficher :");
                                    for (tn, c) in &fields {
                                        let mut on = self
                                            .canvas
                                            .iter()
                                            .find(|t| t.name == *tn)
                                            .and_then(|t| {
                                                t.cols
                                                    .iter()
                                                    .position(|cc| cc == c)
                                                    .map(|i| t.checked[i])
                                            })
                                            .unwrap_or(false);
                                        if ui.checkbox(&mut on, "").changed() {
                                            if let Some(t) =
                                                self.canvas.iter_mut().find(|t| t.name == *tn)
                                            {
                                                if let Some(i) =
                                                    t.cols.iter().position(|cc| cc == c)
                                                {
                                                    t.checked[i] = on;
                                                }
                                            }
                                        }
                                    }
                                    ui.end_row();
                                    // Regroupement (GROUP BY / agrégats, style Access)
                                    ui.strong("Regroupement :");
                                    for (tn, c) in &fields {
                                        let key = format!("{tn}.{c}");
                                        if !self.vq_group.contains_key(&key) {
                                            self.vq_group.insert(key.clone(), String::new());
                                        }
                                        const OPS: [&str; 8] = [
                                            "",
                                            "Regroupement",
                                            "Compte",
                                            "Somme",
                                            "Minimum",
                                            "Maximum",
                                            "Premier",
                                            "Dernier",
                                        ];
                                        let txt = self.vq_group.get_mut(&key).unwrap();
                                        egui::ComboBox::from_id_salt(("vq_group", &key))
                                            .selected_text(
                                                if txt.is_empty() { "—" } else { txt.as_str() },
                                            )
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                for op in OPS {
                                                    let lbl =
                                                        if op.is_empty() { "—" } else { op };
                                                    ui.selectable_value(
                                                        &mut *txt,
                                                        op.to_string(),
                                                        lbl,
                                                    );
                                                }
                                            });
                                    }
                                    ui.end_row();
                                    // Critères
                                    ui.strong("Critères :");
                                    for (tn, c) in &fields {
                                        let key = format!("{tn}.{c}");
                                        if !self.vq_crit.contains_key(&key) {
                                            if let Some(f) =
                                                self.vq_filters.iter().find(|f| f.col == key)
                                            {
                                                self.vq_crit.insert(
                                                    key.clone(),
                                                    format_criteria(&f.op, &f.val),
                                                );
                                            } else {
                                                self.vq_crit.insert(key.clone(), String::new());
                                            }
                                        }
                                        let txt = self.vq_crit.get_mut(&key).unwrap();
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut *txt)
                                                    .desired_width(150.0)
                                                    .hint_text("ex : > 1000"),
                                            )
                                            .changed()
                                        {
                                            crit_changed = true;
                                        }
                                    }
                                    ui.end_row();
                                });
                        });
                    if crit_changed {
                        self.sync_criteria();
                    }
                }
                ui.horizontal(|ui| {
                    ui.label("Limiter à");
                    ui.add(
                        egui::DragValue::new(&mut self.vq_limit)
                            .range(1..=100000)
                            .suffix(" lignes"),
                    );
                });
            });

            // Exécuter (visible dans la vue Visuel)
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let run = ui.add_enabled(
                    !self.vq_running,
                    egui::Button::new(egui::RichText::new("Exécuter").size(16.0))
                        .fill(egui::Color32::from_rgb(30, 110, 70))
                        .min_size(egui::vec2(140.0, 32.0)),
                );
                
                if run.clicked() {
                    self.run_visual();
                    self.vq_view = VqView::Donnees;
                }
                if ui.button("Exporter CSV").clicked() {
                    if let Some(Ok((res, _))) = &self.vq_res {
                        export_csv(&res.cols, &res.rows);
                    }
                }
            });
            } // fin vue Visuel

            // Vue Données : résultat de l'exécution
            if self.vq_view == VqView::Donnees {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.vq_running, egui::Button::new("Exécuter à nouveau"))
                        .clicked()
                    {
                        self.run_visual();
                    }
                    if ui.button("Exporter CSV").clicked() {
                        if let Some(Ok((res, _))) = &self.vq_res {
                            export_csv(&res.cols, &res.rows);
                        }
                    }
                    if let Some(Ok((_, msg))) = &self.vq_res {
                        ui.weak(msg);
                    }
                });
                ui.separator();
                if self.vq_running {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Exécution de la requête en cours…");
                    });
                } else {
                    match self.vq_res.clone() {
                        Some(Ok((r, _msg))) => show_result_scroll(ui, &r, None),
                        Some(Err(e)) => show_error(ui, &e),
                        None => {
                            ui.add_space(6.0);
                            ui.weak("Cliquez sur « Exécuter » dans la vue Visuel pour voir le résultat ici.");
                        }
                    }
                }
            }

            // Vue SQL : traduction en direct du canevas et de la grille
            if self.vq_view == VqView::Sql {
                let sql = self.build_visual_sql();
                self.vq_sql = sql.clone();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.vq_running, egui::Button::new("Exécuter"))
                        .clicked()
                    {
                        self.run_visual();
                        self.vq_view = VqView::Donnees;
                    }
                    if ui.button("Copier").clicked() {
                        ui.ctx().copy_text(sql.clone());
                    }
                    ui.weak("— traduction en direct du canevas et de la grille");
                });
                egui::ScrollArea::vertical()
                    .id_salt("vq_sql_view")
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.vq_sql.clone())
                                .desired_rows(12)
                                .desired_width(f32::INFINITY)
                                .font(egui::TextStyle::Monospace)
                                .interactive(false),
                        );
                    });
            }
        });
    }
}