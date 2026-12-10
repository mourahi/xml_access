//! Onglet « Requête visuelle » : canevas style Access, grille QBE,
//! liaisons et sous-onglets Données / SQL.
use super::super::{
    export_csv, format_criteria, show_error, show_result_grid, split_qualified, App, CvJoin,
    IfSelected, JoinKind, JoinPayload, TablePayload, VqSidebarTab, VqView, VQ_PREFETCH_ROWS,
    VQ_RESULT_ROW_HEIGHT,
};
use eframe::egui;

fn result_batch_size(viewport_height: f32) -> usize {
    let usable_height = (viewport_height - 190.0).max(VQ_RESULT_ROW_HEIGHT);
    let visible_rows = (usable_height / VQ_RESULT_ROW_HEIGHT).ceil() as usize;
    visible_rows
        .saturating_add(VQ_PREFETCH_ROWS + 1)
        .clamp(VQ_PREFETCH_ROWS + 1, 100)
}

fn visible_link_rect(row: egui::Rect, viewport: egui::Rect) -> Option<egui::Rect> {
    let visible = row.intersect(viewport);
    visible.is_positive().then_some(visible)
}

fn link_anchor_rect(row: egui::Rect, viewport: egui::Rect) -> Option<egui::Rect> {
    let left = row.left().max(viewport.left());
    let right = row.right().min(viewport.right());
    if right <= left {
        return None;
    }

    let y = row.center().y.clamp(viewport.top(), viewport.bottom());
    Some(egui::Rect::from_min_max(
        egui::pos2(left, y),
        egui::pos2(right, y),
    ))
}

fn required_canvas_height(canvas_top: f32, window_bottoms: impl IntoIterator<Item = f32>) -> f32 {
    window_bottoms
        .into_iter()
        .fold(300.0_f32, |height, bottom| {
            height.max(bottom - canvas_top + 12.0)
        })
}

pub(crate) fn xml_source_color(source_id: i64) -> egui::Color32 {
    let hue = (source_id.saturating_sub(1) as f64 * 0.618_033_988_749_894_9).fract() as f32;
    let sector = hue * 6.0;
    let chroma = 0.72;
    let x = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match sector as u8 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let channel = |value: f32| ((value + 0.2) * 255.0) as u8;
    egui::Color32::from_rgb(channel(r), channel(g), channel(b))
}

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
        self.vq_page_size = result_batch_size(ctx.content_rect().height());

        // ---------------- Liste latérale ----------------
        egui::SidePanel::left("vq_tables")
            .resizable(true)
            .min_width(170.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let tab_width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                    if ui
                        .add_sized(
                            egui::vec2(tab_width, 28.0),
                            egui::Button::new("Tables")
                                .if_selected(self.vq_sidebar_tab == VqSidebarTab::Tables),
                        )
                        .clicked()
                    {
                        self.vq_sidebar_tab = VqSidebarTab::Tables;
                    }
                    if ui
                        .add_sized(
                            egui::vec2(tab_width, 28.0),
                            egui::Button::new("Requêtes")
                                .if_selected(self.vq_sidebar_tab == VqSidebarTab::Requetes),
                        )
                        .clicked()
                    {
                        self.vq_sidebar_tab = VqSidebarTab::Requetes;
                    }
                });
                ui.separator();
                match self.vq_sidebar_tab {
                    VqSidebarTab::Tables => {
                        ui.weak("Double-cliquer : ouvrir · Glisser : canevas");
                        if ui.button("Actualiser").clicked() {
                            self.refresh_tables();
                            self.table_dirty = true;
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("vq_sidebar_tables")
                            .show(ui, |ui| {
                                let tables = self.tables_by_xml_source();
                                for t in tables {
                                    let selected = self.active_table_tab.as_deref()
                                        == Some(t.name.as_str())
                                        || self.canvas.iter().any(|c| c.name == t.name);
                                    let resp = self.table_list_row(ui, &t, selected);
                                    if resp.drag_started() {
                                        egui::DragAndDrop::set_payload(
                                            ctx,
                                            TablePayload(t.name.clone()),
                                        );
                                    }
                                    if resp.double_clicked() {
                                        self.open_table_tab(&t.name);
                                    }
                                }
                            });
                    }
                    VqSidebarTab::Requetes => {
                        ui.weak("Cliquer pour ouvrir une requête enregistrée");
                        egui::ScrollArea::vertical()
                            .id_salt("vq_sidebar_queries")
                            .show(ui, |ui| {
                                if self.saved_queries.is_empty() {
                                    ui.weak("Aucune requête enregistrée.");
                                }
                                let mut selected_query = None;
                                for query in &self.saved_queries {
                                    if ui
                                        .selectable_label(
                                            self.active_saved_query == Some(query.id),
                                            &query.name,
                                        )
                                        .clicked()
                                    {
                                        selected_query = Some(query.clone());
                                    }
                                }
                                if let Some(query) = selected_query {
                                    self.request_open_saved_query(query, ctx);
                                }
                            });
                    }
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            // Barre d'outils
            let mut export_requested = false;
            ui.horizontal(|ui| {
                ui.heading("Requête visuelle")
                    .on_hover_text("Déplacez une table en faisant glisser sa barre de titre.");
                // Vues de la requête.
                for (v, name) in [
                    (VqView::Visuel, "Visuel"),
                    (VqView::Resultats, "Résultats"),
                    (VqView::Sql, "SQL"),
                ] {
                    let b = ui.add(egui::Button::new(name).if_selected(
                        self.active_table_tab.is_none() && self.vq_view == v,
                    ));
                    if b.clicked() {
                        self.active_table_tab = None;
                        if v == VqView::Sql && !self.vq_sql_dirty {
                            self.vq_sql = self.build_visual_sql();
                        }
                        self.vq_view = v;
                    }
                }
                ui.separator();
                let run = ui.add_enabled(
                    !self.vq_running,
                    egui::Button::new(egui::RichText::new("Exécuter").size(15.0))
                        .fill(egui::Color32::from_rgb(30, 110, 70))
                        .min_size(egui::vec2(120.0, 28.0)),
                );
                if run.clicked() {
                    self.vq_append_page = false;
                    self.refresh_query_cache = self.active_saved_query.is_some();
                    self.run_visual();
                }
                let export_button = ui.add_enabled(
                    !self.vq_running
                        && !self.vq_sql_dirty
                        && self.vq_res.as_ref().is_some_and(Result::is_ok)
                        && self.csv_export_rx.is_none(),
                    egui::Button::new(
                        egui::RichText::new("X")
                            .strong()
                            .size(17.0)
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(33, 115, 70))
                    .min_size(egui::vec2(32.0, 28.0)),
                );
                if export_button
                    .on_hover_text("Exporter toutes les lignes en CSV (Excel)")
                    .clicked()
                {
                    export_requested = true;
                }
                let save_button = ui.add_enabled(
                    !self.vq_running && self.has_unsaved_query_changes(),
                    egui::Button::new("Sauvegarder"),
                );
                if save_button
                    .on_hover_text("Enregistrer les modifications de la requête")
                    .clicked()
                {
                    self.request_save_visual_query();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(Ok(result)) = &self.vq_res {
                        ui.strong(format!("Total : {}", result.total_rows))
                            .on_hover_text("Nombre total de lignes retournées par la requête");
                    }
                    if ui.button("Vider").on_hover_text("Vider le canevas").clicked() {
                        self.request_clear_visual_query(ctx);
                    }
                });
            });
            if !self.open_table_tabs.is_empty() {
                ui.horizontal(|ui| {
                    let table_tabs = self.open_table_tabs.clone();
                    let mut close_table = None;
                    egui::ScrollArea::horizontal()
                        .id_salt("vq_open_table_tabs")
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for table in table_tabs {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(&table).if_selected(
                                                    self.active_table_tab.as_deref()
                                                        == Some(table.as_str()),
                                                ),
                                            )
                                            .clicked()
                                        {
                                            self.open_table_tab(&table);
                                        }
                                        if ui
                                            .small_button("×")
                                            .on_hover_text("Fermer l'onglet")
                                            .clicked()
                                        {
                                            close_table = Some(table.clone());
                                        }
                                    });
                                }
                            });
                        });
                    if let Some(table) = close_table {
                        self.close_table_tab(&table);
                    }
                });
            }
            if export_requested {
                let export = self.db.as_ref().map(|db| {
                    let saved_query_id = self.active_saved_query.filter(|id| {
                        self.saved_queries
                            .iter()
                            .any(|query| query.id == *id && query.sql == self.vq_sql)
                    });
                    export_csv(
                        db.path.clone(),
                        self.vq_sql.clone(),
                        saved_query_id,
                    )
                });
                if let Some(rx) = export {
                    self.track_csv_export(rx);
                }
            }
            ui.separator();

            if let Some(table) = self.active_table_tab.clone() {
                self.ui_table_tab(ui, &table);
            }

            if self.active_table_tab.is_none() && self.vq_view == VqView::Visuel {
            // ---------------- Canevas ----------------
            let canvas_top = ui.available_rect_before_wrap().top();
            let window_bottoms = self.canvas.iter().map(|table| {
                let id = egui::Id::new(("cv_win", table.name.clone()));
                ctx.memory(|memory| memory.area_rect(id))
                    .map(|rect| rect.bottom())
                    .unwrap_or(canvas_top + table.pos.y + 320.0)
            });
            let canvas_height = required_canvas_height(canvas_top, window_bottoms);
            let (crect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), canvas_height),
                egui::Sense::hover(),
            );
            ui.painter_at(crect).rect_filled(crect, 6.0, egui::Color32::from_rgb(22, 24, 28));

            let pointer = ctx.input(|i| i.pointer.interact_pos());
            let released = ctx.input(|i| i.pointer.any_released());

            // Peintre au-dessus des fenêtres : traits de liaison + fantôme
            let ov = ctx
                .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("cv_overlay"),
                ))
                .with_clip_rect(crect);

            let mut col_rects: Vec<((String, String), egui::Rect)> = Vec::new();
            let mut link_rects: Vec<((String, String), egui::Rect)> = Vec::new();
            let mut removed_table: Option<String> = None;
            let mut remove_join: Option<usize> = None;
            // changements de la ligne Regroupement à appliquer après la boucle
            let mut group_changes: Vec<(String, String, bool)> = Vec::new();
            let show_internal_columns = self.show_internal_columns;

            // Boîtes de tables = vraies fenêtres egui, déplaçables par leur barre de titre
            for t in &mut self.canvas {
                let win_id = egui::Id::new(("cv_win", t.name.clone()));
                let source_id = self
                    .tables
                    .iter()
                    .find(|table| table.name == t.name)
                    .and_then(|table| table.source_id);
                let source_color = source_id
                    .map(xml_source_color)
                    .unwrap_or(egui::Color32::from_rgb(150, 155, 165));
                let title_font = ctx.style().text_styles[&egui::TextStyle::Heading].clone();
                let mut title = egui::text::LayoutJob::default();
                title.append(
                    "●",
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(10.0),
                        color: source_color,
                        ..Default::default()
                    },
                );
                title.append(" ", 0.0, egui::TextFormat::default());
                title.append(
                    &t.name,
                    0.0,
                    egui::TextFormat {
                        font_id: title_font.clone(),
                        color: egui::Color32::WHITE,
                        ..Default::default()
                    },
                );
                let visible_indices: Vec<usize> = t
                    .cols
                    .iter()
                    .enumerate()
                    .filter_map(|(i, column)| {
                        (show_internal_columns || !crate::db::is_internal_column(column))
                            .then_some(i)
                    })
                    .collect();
                let widest_label = ctx.fonts_mut(|fonts| {
                    let title_width = fonts
                        .layout_no_wrap(
                            t.name.clone(),
                            title_font,
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x;
                    visible_indices
                        .iter()
                        .map(|&i| {
                            fonts
                                .layout_no_wrap(
                                    t.cols[i].clone(),
                                    egui::FontId::monospace(12.0),
                                    egui::Color32::WHITE,
                                )
                                .size()
                                .x
                        })
                        .fold(title_width, f32::max)
                });
                let content_width = widest_label + 40.0;
                let window_width = content_width + 20.0;
                let mut open = true;
                egui::Window::new(title)
                    .id(win_id)
                    .open(&mut open)
                    .default_pos(crect.min + t.pos)
                    .default_width(window_width)
                    .min_width(window_width)
                    .max_width(window_width)
                    .default_height(260.0)
                    .min_height(140.0)
                    .collapsible(false)
                    .movable(true)
                    .resizable([false, true])
                    .frame(
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(40, 44, 52))
                            .corner_radius(6.0)
                            .inner_margin(8.0)
                            .stroke(egui::Stroke::new(
                                1.0_f32,
                                egui::Color32::from_rgb(70, 78, 90),
                            )),
                    )
                    .show(ctx, |ui| {
                        // Colonnes dans une zone défilante : les grandes tables
                        // ne débordent plus du canevas. Style Access : corps blanc,
                        // colonnes en texte sombre, cliquer sur une colonne la
                        // sélectionne, la faire glisser crée une liaison.
                        egui::ScrollArea::vertical()
                            .id_salt(win_id.with("cols"))
                            .max_height(ui.available_height())
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let column_viewport = ui.clip_rect();
                                ui.set_min_width(content_width);
                                // Ligne "*" : toutes les colonnes
                                let all_on = !visible_indices.is_empty()
                                    && visible_indices.iter().all(|&i| t.checked[i]);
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
                                    for &i in &visible_indices {
                                        t.checked[i] = v;
                                    }
                                }
                                let sr = star.rect;
                                let sr_right = ui.min_rect().right().max(sr.right());
                                ui.painter().hline(
                                    sr.left()..=sr_right,
                                    sr.bottom(),
                                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(225, 227, 232)),
                                );
                                for i in visible_indices {
                                    let c = t.cols[i].clone();
                                    // Case à cocher + nom de colonne, aligné à gauche
                                    let row = ui.horizontal(|ui| {
                                        let mut on = t.checked[i];
                                        if ui.checkbox(&mut on, "").changed() {
                                            t.checked[i] = on;
                                            group_changes.push((t.name.clone(), c.clone(), on));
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
                                            group_changes.push((t.name.clone(), c.clone(), t.checked[i]));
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
                                    let key = (t.name.clone(), c.clone());
                                    if let Some(anchor) = link_anchor_rect(lr, column_viewport) {
                                        link_rects.push((key.clone(), anchor));
                                    }
                                    if let Some(visible_row) = visible_link_rect(lr, column_viewport) {
                                        col_rects.push((key, visible_row));
                                    }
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
            let current_window_bottoms = self.canvas.iter().filter_map(|table| {
                let id = egui::Id::new(("cv_win", table.name.clone()));
                ctx.memory(|memory| memory.area_rect(id).map(|rect| rect.bottom()))
            });
            let current_canvas_height = required_canvas_height(crect.top(), current_window_bottoms);
            if (current_canvas_height - crect.height()).abs() > 1.0 {
                ctx.request_repaint();
            }

            for (tn, cn, on) in group_changes {
                self.sync_col_group(&tn, &cn, on);
            }

            // Liaisons existantes (cliquer sur un trait pour le sélectionner)
            if let Some(p) = pointer {
                if p.y < crect.top() {
                    self.selected_join = None;
                }
            }
            for (ji, j) in self.joins.iter().enumerate() {
                let ra = link_rects.iter().find(|(k, _)| *k == j.a).map(|(_, r)| *r);
                let rb = link_rects.iter().find(|(k, _)| *k == j.b).map(|(_, r)| *r);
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
                                    kind: JoinKind::Gauche,
                                });
                                self.status = format!("Liaison {} → {} créée (tous à gauche).", pay.col, c);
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
                        .flat_map(|t| {
                            t.cols
                                .iter()
                                .filter(|c| {
                                    self.show_internal_columns
                                        || !crate::db::is_internal_column(c)
                                })
                                .map(move |c| (t.name.clone(), c.clone()))
                        })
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
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.group(|ui| {
                ui.heading("Grille de requête");
                // Champs affichés : une colonne de grille par champ
                let mut fields: Vec<(String, String)> = Vec::new();
                for t in &self.canvas {
                    for (c, on) in t.cols.iter().zip(&t.checked) {
                        if *on
                            && (self.show_internal_columns || !crate::db::is_internal_column(c))
                        {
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
                                            self.set_col_checked(tn, c, on);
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
            });

            } // fin vue Visuel

            // Vue Données : résultat de l'exécution
            if self.active_table_tab.is_none() && self.vq_view == VqView::Resultats {
                ui.add_space(4.0);
                ui.separator();
                if self.vq_running && self.vq_res.is_none() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Exécution de la requête en cours…");
                    });
                } else {
                    if self.vq_running {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Chargement des lignes suivantes…");
                        });
                    }
                    let mut load_next_page = false;
                    match self.vq_res.as_ref() {
                        Some(Ok(result)) => {
                            load_next_page = show_result_grid(ui, &result.data);
                        }
                        Some(Err(e)) => show_error(ui, e),
                        None => {
                            ui.add_space(6.0);
                            ui.weak("Cliquez sur « Exécuter » dans la vue Visuel pour voir le résultat ici.");
                        }

                    }
                    if load_next_page && self.vq_has_more && !self.vq_running {
                        self.load_next_visual_page();
                    }
                }
            }

            // Vue SQL : édition du SQL et synchronisation vers le canevas
            if self.active_table_tab.is_none() && self.vq_view == VqView::Sql {
                ui.add_space(4.0);
                let mut apply = false;
                let mut reset = false;
                ui.horizontal(|ui| {
                    if ui.button("Copier").clicked() {
                        ui.ctx().copy_text(self.vq_sql.clone());
                    }
                    if ui.button("Appliquer au visuel").clicked() {
                        apply = true;
                    }
                    if ui.button("Réinitialiser").clicked() {
                        reset = true;
                    }
                    ui.weak(if self.vq_sql_dirty {
                        "Modifié — appliquez pour synchroniser le canevas"
                    } else {
                        "Les modifications sont répercutées dans le canevas après application"
                    });
                });
                egui::ScrollArea::vertical()
                    .id_salt("vq_sql_view")
                    .show(ui, |ui| {
                        let response = ui.add(
                            egui::TextEdit::multiline(&mut self.vq_sql)
                                .desired_rows(12)
                                .desired_width(f32::INFINITY)
                                .font(egui::TextStyle::Monospace),
                        );
                        if response.changed() {
                            self.vq_sql_dirty = true;
                        }
                    });
                if reset {
                    self.vq_sql = self.build_visual_sql();
                    self.vq_sql_dirty = false;
                } else if apply {
                    let sql = self.vq_sql.clone();
                    if let Err(e) = self.apply_visual_sql(&sql) {
                        self.status = format!("SQL non appliqué : {e}");
                    }
                }
            }

        });
    }
}

#[cfg(test)]
mod tests {
    use super::{
        link_anchor_rect, required_canvas_height, result_batch_size, visible_link_rect,
        xml_source_color,
    };
    use crate::app::VQ_PREFETCH_ROWS;
    use eframe::egui;

    #[test]
    fn result_batch_size_depends_on_viewport_height() {
        let short = result_batch_size(480.0);
        let tall = result_batch_size(900.0);

        assert!(short > VQ_PREFETCH_ROWS);
        assert!(tall > short);
        assert!(tall <= 100);
        assert_eq!(result_batch_size(0.0), VQ_PREFETCH_ROWS + 2);
        assert!(result_batch_size(10_000.0) <= 100);
    }

    #[test]
    fn les_lignes_hors_de_la_zone_defilante_ne_sont_pas_des_ancrages() {
        let viewport = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let hidden = egui::Rect::from_min_max(egui::pos2(10.0, -20.0), egui::pos2(90.0, -5.0));
        let partial = egui::Rect::from_min_max(egui::pos2(10.0, 90.0), egui::pos2(120.0, 110.0));

        assert!(visible_link_rect(hidden, viewport).is_none());
        let visible = visible_link_rect(partial, viewport).unwrap();
        assert_eq!(visible.min, egui::pos2(10.0, 90.0));
        assert_eq!(visible.max, egui::pos2(100.0, 100.0));
    }

    #[test]
    fn les_liaisons_restent_ancrees_au_bord_pour_les_colonnes_cachees() {
        let viewport = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let hidden_above =
            egui::Rect::from_min_max(egui::pos2(10.0, -20.0), egui::pos2(90.0, -5.0));
        let hidden_below =
            egui::Rect::from_min_max(egui::pos2(10.0, 105.0), egui::pos2(90.0, 120.0));
        let visible = egui::Rect::from_min_max(egui::pos2(10.0, 30.0), egui::pos2(90.0, 50.0));

        assert_eq!(
            link_anchor_rect(visible, viewport).unwrap().center().y,
            visible.center().y
        );
        assert_eq!(
            link_anchor_rect(hidden_above, viewport).unwrap().center().y,
            viewport.top()
        );
        assert_eq!(
            link_anchor_rect(hidden_below, viewport).unwrap().center().y,
            viewport.bottom()
        );
    }

    #[test]
    fn les_tables_d_une_meme_source_partagent_une_couleur() {
        assert_eq!(xml_source_color(1), xml_source_color(1));
        assert_ne!(xml_source_color(1), xml_source_color(2));
    }

    #[test]
    fn le_canevas_reserve_la_place_des_fenetres_avant_la_grille() {
        assert_eq!(required_canvas_height(100.0, []), 300.0);
        assert_eq!(required_canvas_height(100.0, [480.0]), 392.0);
    }
}
