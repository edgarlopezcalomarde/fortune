// Sin consola en la versión final.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod data;

use std::path::PathBuf;

use chrono::NaiveDate;
use data::{Asset, *};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    tab::TabBar,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
};
use gpui_kit::*;

const RECORDS: usize = 0;
const ACCOUNTS: usize = 1;
const ASSETS: usize = 2;
const PROJECTION: usize = 3;

fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// Lo que necesita una tabla editable. La primera fila es la del registro nuevo.
struct Editor {
    app: WeakEntity<Fortune>,
    /// Input de la fila nueva por columna; `None`: desplegable o calculada.
    new: Vec<Option<Entity<InputState>>>,
    /// Tipo elegido en la fila nueva.
    choice: &'static str,
    choices: Vec<&'static str>,
    /// (fila de la `Sheet`, columna, input) de la celda abierta.
    cell: Option<(usize, usize, Entity<InputState>)>,
    confirm_delete: Option<usize>,
}

/// La columna 1 es el tipo en las dos tablas editables.
const CHOICE_COL: usize = 1;

/// Tabla genérica sobre una `Sheet`, con orden y filtro.
struct Grid {
    sheet: Sheet,
    columns: Vec<Column>,
    /// Fila visible (sin contar la nueva) -> fila de la `Sheet`.
    order: Vec<usize>,
    filter: String,
    sort: Option<(usize, ColumnSort)>,
    editor: Option<Editor>,
}

impl Grid {
    fn new(sheet: Sheet, editor: Option<Editor>) -> Self {
        let mut columns: Vec<Column> = sheet
            .headers
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let width = match *name {
                    "Nota" => 300.,
                    "Tipo" => 200.,
                    _ => 140.,
                };
                Column::new(i.to_string(), *name).width(width).sortable()
            })
            .collect();
        if editor.is_some() {
            columns.push(Column::new("actions", "").width(110.));
        }
        let empty = Sheet { name: sheet.name, headers: sheet.headers, rows: Vec::new() };
        let mut grid = Grid { sheet: empty, columns, order: Vec::new(), filter: String::new(), sort: None, editor };
        grid.set_sheet(sheet);
        grid
    }

    fn set_sheet(&mut self, sheet: Sheet) {
        // Las columnas de importes solo se conocen cuando hay filas.
        for (i, column) in self.columns.iter_mut().enumerate().take(sheet.headers.len()) {
            if matches!(sheet.rows.first().map(|r| &r[i]), Some(Cell::Money(_))) {
                *column = column.clone().text_right();
            }
        }
        self.sheet = sheet;
        self.arrange();
    }

    fn arrange(&mut self) {
        let needle = self.filter.to_lowercase();
        let rows = &self.sheet.rows;
        self.order = (0..rows.len())
            .filter(|&i| needle.is_empty() || rows[i].iter().any(|c| c.show().to_lowercase().contains(&needle)))
            .collect();
        match self.sort {
            Some((c, ColumnSort::Ascending)) => self.order.sort_by(|&a, &b| rows[a][c].cmp(&rows[b][c])),
            Some((c, ColumnSort::Descending)) => self.order.sort_by(|&a, &b| rows[b][c].cmp(&rows[a][c])),
            _ => {}
        }
    }
}

/// Alto de un control dentro de una celda.
const FIELD_H: Pixels = px(31.);

/// Come el relleno de la celda (8 × 4) para que el control la ocupe entera (32 px menos su borde).
fn fill(control: impl IntoElement) -> AnyElement {
    div().mx(px(-8.)).my(px(-4.)).child(control).into_any_element()
}

/// `Input::h` solo actúa en multilínea: el alto va por el estilo.
fn cell_input(state: &Entity<InputState>) -> Input {
    Styled::h(Input::new(state).small().w_full(), FIELD_H).rounded_none()
}

/// Desplegable de tipo; `row` es `None` en la fila nueva.
fn choice_menu(editor: &Editor, row: Option<usize>, label: String, id: usize) -> AnyElement {
    let app = editor.app.clone();
    let choices = editor.choices.clone();
    let button = Button::new(("choice", id));
    // Recuadro solo en la fila nueva, como sus inputs; en las guardadas es una celda más.
    let button = if row.is_none() { button.outline() } else { button.ghost() };
    let button = button
        .small()
        .w_full()
        .h(FIELD_H)
        .rounded_none()
        .dropdown_caret(true)
        .label(label)
        .dropdown_menu(move |mut menu, _, _| {
            for (i, &name) in choices.iter().enumerate() {
                let app = app.clone();
                menu = menu.item(PopupMenuItem::new(name).on_click(move |_, window, cx| {
                    app.update(cx, |this, cx| this.choose(row, i, window, cx)).ok();
                }));
            }
            menu
        });
    fill(button)
}

const ACCOUNT_COL: usize = 2;
const CATEGORY_COL: usize = 3;

impl Grid {
    /// Cuentas o categorías ya usadas; las categorías, primero por el tipo de la fila.
    fn options(&self, col: usize, kind: &str) -> Vec<String> {
        // Un reembolso usa las categorías de los gastos.
        let kind = if kind == Kind::Reembolso.label() { Kind::Gasto.label() } else { kind };
        let collect = |only_kind: bool| {
            let mut values: Vec<String> = self
                .sheet
                .rows
                .iter()
                .filter(|r| !only_kind || r[CHOICE_COL].show() == kind)
                .map(|r| r[col].show())
                .filter(|v| !v.is_empty())
                .collect();
            values.sort_by_key(|v| v.to_lowercase());
            values.dedup();
            values
        };
        let same_kind = if col == CATEGORY_COL { collect(true) } else { Vec::new() };
        if same_kind.is_empty() { collect(false) } else { same_kind }
    }

    fn has_options(&self, col: usize) -> bool {
        self.sheet.name == "Movimientos" && (col == ACCOUNT_COL || col == CATEGORY_COL)
    }
}

fn options_button(id: usize, options: Vec<String>, pick: impl Fn(String, &mut Window, &mut App) + 'static) -> AnyElement {
    let pick = std::rc::Rc::new(pick);
    Button::new(("options", id))
        .ghost()
        .xsmall()
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for value in &options {
                let (pick, value) = (pick.clone(), value.clone());
                menu = menu.item(PopupMenuItem::new(value.clone()).on_click(move |_, window, cx| {
                    pick(value.clone(), window, cx);
                }));
            }
            menu.max_h(px(300.)).scrollable(true)
        })
        .into_any_element()
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.order.len() + usize::from(self.editor.is_some())
    }

    fn column(&self, col: usize, _: &App) -> Column {
        self.columns[col].clone()
    }

    fn perform_sort(&mut self, col: usize, sort: ColumnSort, _: &mut Window, _: &mut Context<TableState<Self>>) {
        self.sort = Some((col, sort));
        self.arrange();
    }

    fn render_td(&mut self, row: usize, col: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let id = row * 16 + col;
        let actions = col == self.sheet.headers.len();

        if let Some(editor) = &self.editor
            && row == 0
        {
            if actions {
                let app = editor.app.clone();
                return Button::new("add")
                    .primary()
                    .small()
                    .label("Añadir")
                    .on_click(move |_, window, cx| {
                        app.update(cx, |this, cx| this.add(window, cx)).ok();
                    })
                    .into_any_element();
            }
            return match &editor.new[col] {
                Some(state) => {
                    let mut field = cell_input(state).aria_label(self.sheet.headers[col]);
                    if self.has_options(col) {
                        let options = self.options(col, editor.choice);
                        if !options.is_empty() {
                            let state = state.clone();
                            field = field.suffix(options_button(id, options, move |value, window, cx| {
                                set(&state, value, window, cx);
                            }));
                        }
                    }
                    fill(field)
                }
                None if col == CHOICE_COL => choice_menu(editor, None, editor.choice.to_string(), id),
                None => div().into_any_element(),
            };
        }

        let index = self.order[row - usize::from(self.editor.is_some())];
        if let Some(editor) = &self.editor {
            if actions {
                let app = editor.app.clone();
                let confirm = editor.confirm_delete == Some(index);
                let button = Button::new(("delete", id)).small();
                return if confirm { button.danger() } else { button.ghost() }
                    .label(if confirm { "¿Borrar?" } else { "Borrar" })
                    .on_click(move |_, _, cx| {
                        app.update(cx, |this, cx| this.delete(index, cx)).ok();
                    })
                    .into_any_element();
            }
            if let Some((r, c, state)) = &editor.cell
                && (*r, *c) == (index, col)
            {
                let app = editor.app.clone();
                let field = div()
                    .capture_key_down(move |event, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            app.update(cx, |this, cx| this.cancel_edit(window, cx)).ok();
                        }
                    })
                    .child(cell_input(state).aria_label(self.sheet.headers[col]));
                return fill(field);
            }
            if col == CHOICE_COL {
                return choice_menu(editor, Some(index), self.sheet.rows[index][col].show(), id);
            }
        }

        let cell = &self.sheet.rows[index][col];
        let mut out = div().w_full().h_full().child(cell.show());
        if let Cell::Money(v) = cell {
            out = out.text_right();
            if *v < 0 {
                out = out.text_color(cx.theme().danger);
            }
        }
        if let Some(editor) = &self.editor
            && self.has_options(col)
        {
            let app = editor.app.clone();
            let pick_app = editor.app.clone();
            let options = self.options(col, &self.sheet.rows[index][CHOICE_COL].show());
            return div()
                .flex()
                .items_center()
                .w_full()
                .h_full()
                .child(out.flex_1().id(("cell", id)).cursor_text().on_click(move |_, window, cx| {
                    app.update(cx, |this, cx| this.start_edit(index, col, window, cx)).ok();
                }))
                .child(options_button(id, options, move |value, _, cx| {
                    pick_app.update(cx, |this, cx| this.pick(index, col, value, cx)).ok();
                }))
                .into_any_element();
        }
        // "Valor hoy" es calculado: no se edita.
        match &self.editor {
            Some(editor) if editor.new[col].is_some() => {
                let app = editor.app.clone();
                out.id(("cell", id))
                    .cursor_text()
                    .on_click(move |_, window, cx| {
                        app.update(cx, |this, cx| this.start_edit(index, col, window, cx)).ok();
                    })
                    .into_any_element()
            }
            _ => out.into_any_element(),
        }
    }
}

struct CellEdit {
    row: usize,
    col: usize,
    input: Entity<InputState>,
    _events: Subscription,
}

const BASE_LABELS: [&str; 6] = [
    "Ingreso principal €/mes",
    "Otros ingresos €/mes",
    "Gasto €/mes",
    "Subida sueldo % anual",
    "Inflación % anual",
    "Años (1-60)",
];

/// Inversiones, hipotecas y sabáticos: título y campos, en el orden de `Scenario`.
const SECTIONS: [(&str, &[&str]); 3] = [
    ("Inversiones", &["Nombre", "Capital actual €", "% del ahorro", "Rentabilidad % anual"]),
    (
        "Hipotecas",
        &[
            "Año de compra",
            "Precio vivienda €",
            "Entrada €",
            "Gastos compra %",
            "Interés fijo % anual",
            "Plazo (años)",
            "Alquiler ahorrado €",
            "Revalorización %",
            "Años fijos (vacío: todo)",
            "Euríbor % (variable)",
            "Diferencial %",
            "Euríbor: cambio/año",
        ],
    ),
    ("Años sabáticos", &["Desde el año", "Meses", "Ingreso principal €/mes", "Gasto €/mes (vacío: igual)"]),
];

struct Fortune {
    data: Data,
    path: PathBuf,
    /// `false` si el archivo no se pudo leer: no se escribe nada encima.
    writable: bool,
    status: String,
    tab: usize,
    tables: [Entity<TableState<Grid>>; 4],
    search: Entity<InputState>,
    /// Fecha, cuenta, categoría, nota, importe.
    record: [Entity<InputState>; 5],
    kind: Kind,
    /// Nombre, fecha, valor, % anual.
    asset: [Entity<InputState>; 4],
    asset_type: AssetType,
    /// Celda abierta en la pestaña activa.
    edit: Option<CellEdit>,
    /// Fila pendiente de confirmar borrado en la pestaña activa.
    confirm_delete: Option<usize>,
    /// Ingreso principal, otros ingresos, gasto, subida %, inflación %, años.
    plan: [Entity<InputState>; 6],
    /// Filas de cada bloque de `SECTIONS`.
    sections: [Vec<Vec<Entity<InputState>>>; 3],
    plan_touched: bool,
}

fn input(placeholder: &'static str, window: &mut Window, cx: &mut Context<Fortune>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

fn set(input: &Entity<InputState>, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let value = value.into();
    input.update(cx, |i, cx| i.set_value(value, window, cx));
}

fn get(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}

impl Fortune {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = data_path();
        let (data, writable, status) = match load(&path) {
            Ok(data) => (data, true, format!("Datos en {}", path.display())),
            Err(e) => (
                Data::default(),
                false,
                format!("No se puede leer {} ({e}). No se guardará nada; revisa el archivo o data.bak.", path.display()),
            ),
        };

        let search = input("Buscar en movimientos…", window, cx);
        cx.subscribe_in(&search, window, |this, search, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let filter = get(search, cx);
                this.tables[RECORDS].update(cx, |t, cx| {
                    t.delegate_mut().filter = filter;
                    t.delegate_mut().arrange();
                    t.clear_selection(cx);
                    t.refresh(cx);
                });
            }
        })
        .detach();

        let record = ["dd/mm/aaaa", "Cuenta", "Categoría", "Nota", "0,00"].map(|p| input(p, window, cx));
        let asset = ["Nombre", "dd/mm/aaaa", "Valor", "% anual"].map(|p| input(p, window, cx));
        for field in record.iter().chain(&asset) {
            cx.subscribe_in(field, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add(window, cx);
                }
            })
            .detach();
        }
        set(&record[0], date_text(today()), window, cx);
        set(&asset[1], date_text(today()), window, cx);
        set(&asset[3], AssetType::Vivienda.default_rate().to_string(), window, cx);

        let records_editor = Editor {
            app: cx.weak_entity(),
            new: [Some(0), None, Some(1), Some(2), Some(3), Some(4)].map(|i| i.map(|i: usize| record[i].clone())).to_vec(),
            choice: Kind::Gasto.label(),
            choices: Kind::ALL.map(Kind::label).to_vec(),
            cell: None,
            confirm_delete: None,
        };
        let assets_editor = Editor {
            app: cx.weak_entity(),
            new: [Some(0), None, Some(1), Some(2), Some(3), None].map(|i| i.map(|i: usize| asset[i].clone())).to_vec(),
            choice: AssetType::Vivienda.label(),
            choices: AssetType::ALL.map(AssetType::label).to_vec(),
            cell: None,
            confirm_delete: None,
        };
        let tables = [
            (records_sheet(&data), Some(records_editor)),
            (accounts_sheet(&data), None),
            (assets_sheet(&data, today()), Some(assets_editor)),
            (projection_sheet(&[]), None),
        ]
        .map(|(sheet, editor)| {
            let editable = editor.is_some();
            cx.new(|cx| {
                TableState::new(Grid::new(sheet, editor), window, cx)
                    .col_movable(false)
                    .row_selectable(!editable)
                    .frozen_rows(usize::from(editable))
            })
        });

        let plan = std::array::from_fn(|_| plan_input(String::new(), window, cx));

        let mut this = Fortune {
            data,
            path,
            writable,
            status,
            tab: RECORDS,
            tables,
            search,
            record,
            kind: Kind::Gasto,
            asset,
            asset_type: AssetType::Vivienda,
            edit: None,
            confirm_delete: None,
            plan,
            sections: Default::default(),
            plan_touched: false,
        };
        let scenario = this.data.scenario.clone().unwrap_or_else(|| this.data.default_scenario(today()));
        this.load_scenario(&scenario, window, cx);
        this
    }

    fn load_scenario(&mut self, scenario: &Scenario, window: &mut Window, cx: &mut Context<Self>) {
        for (field, value) in self.plan.iter().zip(&scenario.base) {
            set(field, value.clone(), window, cx);
        }
        let blocks = [&scenario.invest, &scenario.mortgages, &scenario.sabbaticals];
        self.sections = std::array::from_fn(|s| {
            blocks[s]
                .iter()
                .map(|row| {
                    (0..SECTIONS[s].1.len())
                        .map(|i| plan_input(row.get(i).cloned().unwrap_or_default(), window, cx))
                        .collect()
                })
                .collect()
        });
        self.recompute(cx);
    }

    /// Lo que hay escrito ahora en la pestaña.
    fn scenario(&self, cx: &App) -> Scenario {
        let [invest, mortgages, sabbaticals] = self
            .sections
            .each_ref()
            .map(|rows| rows.iter().map(|row| row.iter().map(|i| get(i, cx)).collect()).collect());
        Scenario { base: self.plan.each_ref().map(|i| get(i, cx)), invest, mortgages, sabbaticals }
    }

    fn save_scenario(&mut self, cx: &mut Context<Self>) {
        let scenario = self.scenario(cx);
        if self.plan_touched && self.data.scenario.as_ref() != Some(&scenario) {
            let new = Data { scenario: Some(scenario), ..self.data.clone() };
            self.commit(new, "Escenario guardado.", cx);
        }
    }

    /// Vuelve a leer ingresos, gasto y capital invertido de los movimientos.
    fn prefill_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fresh = self.data.default_scenario(today());
        let mut scenario = self.scenario(cx);
        scenario.base[..3].clone_from_slice(&fresh.base[..3]);
        if let Some(first) = scenario.invest.first_mut() {
            first[1] = fresh.invest[0][1].clone();
        }
        self.load_scenario(&scenario, window, cx);
        self.plan_touched = true;
        self.save_scenario(cx);
    }

    fn add_row(&mut self, section: usize, values: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let row = values.iter().map(|v| plan_input(v.clone(), window, cx)).collect();
        self.sections[section].push(row);
        self.plan_touched = true;
        self.recompute(cx);
        self.save_scenario(cx);
    }

    fn remove_row(&mut self, section: usize, row: usize, cx: &mut Context<Self>) {
        self.sections[section].remove(row);
        self.plan_touched = true;
        self.recompute(cx);
        self.save_scenario(cx);
    }

    fn projection(&self, cx: &App) -> Result<Vec<YearRow>, String> {
        let plan = self.scenario(cx).plan(&self.data, today())?;
        Ok(project(&self.data, plan, today()))
    }

    fn recompute(&mut self, cx: &mut Context<Self>) {
        let rows = self.projection(cx).unwrap_or_default();
        self.show_sheet(PROJECTION, projection_sheet(&rows), cx);
    }

    fn show_sheet(&mut self, tab: usize, sheet: Sheet, cx: &mut Context<Self>) {
        self.tables[tab].update(cx, |t, cx| {
            t.delegate_mut().set_sheet(sheet);
            t.clear_selection(cx);
            t.refresh(cx);
        });
        cx.notify();
    }

    /// Guarda primero y solo entonces aplica el cambio.
    fn commit(&mut self, new: Data, message: &str, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if !self.writable {
            return false;
        }
        if let Err(e) = save(&self.path, &new) {
            self.status = format!("No se pudo guardar: {e}");
            return false;
        }
        self.data = new;
        self.status = message.to_string();
        self.confirm_delete = None;
        self.show_sheet(RECORDS, records_sheet(&self.data), cx);
        self.show_sheet(ACCOUNTS, accounts_sheet(&self.data), cx);
        self.show_sheet(ASSETS, assets_sheet(&self.data, today()), cx);
        self.recompute(cx);
        true
    }

    /// Lleva a la tabla activa el tipo elegido, la celda abierta y el borrado pendiente.
    fn sync(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.tab != RECORDS && self.tab != ASSETS {
            return;
        }
        let choice = if self.tab == RECORDS { self.kind.label() } else { self.asset_type.label() };
        let cell = self.edit.as_ref().map(|e| (e.row, e.col, e.input.clone()));
        let confirm_delete = self.confirm_delete;
        self.tables[self.tab].update(cx, |t, cx| {
            if let Some(editor) = &mut t.delegate_mut().editor {
                (editor.choice, editor.cell, editor.confirm_delete) = (choice, cell, confirm_delete);
            }
            cx.notify();
        });
    }

    fn fail(&mut self, message: &str, cx: &mut Context<Self>) {
        self.status = message.to_string();
        cx.notify();
    }

    /// Guarda la fila nueva.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_edit(false, cx) {
            return;
        }
        let mut new = self.data.clone();
        let result = if self.tab == RECORDS {
            let values = self.record.each_ref().map(|i| get(i, cx));
            Record::parse(values.each_ref().map(String::as_str), self.kind).map(|r| new.put_record(None, r))
        } else {
            let values = self.asset.each_ref().map(|i| get(i, cx));
            Asset::parse(values.each_ref().map(String::as_str), self.asset_type, today()).map(|a| new.assets.push(a))
        };
        if let Err(e) = result {
            return self.fail(e, cx);
        }
        if !self.commit(new, "Añadido.", cx) {
            return;
        }
        // Fecha y cuenta se conservan para apuntar varios seguidos.
        if self.tab == RECORDS {
            for field in &self.record[2..] {
                set(field, "", window, cx);
            }
        } else {
            set(&self.asset[0], "", window, cx);
            set(&self.asset[2], "", window, cx);
        }
    }

    /// Texto de cada columna de una fila, tal como se ve en la tabla.
    fn row_text(&self, row: usize) -> Vec<String> {
        let sheet = if self.tab == RECORDS { records_sheet(&self.data) } else { assets_sheet(&self.data, today()) };
        sheet.rows[row].iter().map(Cell::show).collect()
    }

    /// Datos resultantes de escribir `text` en una celda, con el tipo indicado o el que tenía.
    fn changed(&self, row: usize, col: usize, text: String, choice: Option<usize>) -> Result<Data, &'static str> {
        let mut values = self.row_text(row);
        values[col] = text;
        let v = |i: usize| values[i].as_str();
        let mut new = self.data.clone();
        if self.tab == RECORDS {
            let kind = choice.map_or(new.records[row].kind, |i| Kind::ALL[i]);
            let record = Record::parse([v(0), v(2), v(3), v(4), v(5)], kind)?;
            new.put_record(Some(row), record);
        } else {
            let kind = choice.map_or(new.assets[row].kind, |i| AssetType::ALL[i]);
            new.assets[row] = Asset::parse([v(0), v(2), v(3), v(4)], kind, today())?;
        }
        Ok(new)
    }

    /// Cierra la celda abierta guardando el cambio. Si no es válido devuelve
    /// `false` y, con `discard`, la cierra igualmente.
    fn finish_edit(&mut self, discard: bool, cx: &mut Context<Self>) -> bool {
        let Some(edit) = &self.edit else { return true };
        let (row, col, text) = (edit.row, edit.col, get(&edit.input, cx));
        let result = if text == self.row_text(row)[col].trim() {
            Ok(None)
        } else {
            self.changed(row, col, text, None).map(Some)
        };
        match result {
            Ok(new) => {
                self.edit = None;
                let saved = new.is_none_or(|new| self.commit(new, "Guardado.", cx));
                self.sync(cx);
                saved
            }
            Err(e) => {
                if discard {
                    self.edit = None;
                    self.sync(cx);
                }
                self.fail(e, cx);
                false
            }
        }
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        window.blur(cx);
        self.sync(cx);
    }

    /// Cierra la celda abierta y devuelve dónde ha quedado la fila `row`
    /// (cambiar una fecha reordena los movimientos).
    fn settle(&mut self, row: usize, cx: &mut Context<Self>) -> Option<usize> {
        let Some(edited) = self.edit.as_ref().map(|e| e.row) else { return Some(row) };
        let other = (self.tab == RECORDS && edited != row).then(|| self.data.records[row].clone());
        self.finish_edit(true, cx);
        match other {
            Some(record) => self.data.records.iter().position(|r| *r == record),
            None => Some(row),
        }
    }

    fn start_edit(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.settle(row, cx) else { return };
        self.confirm_delete = None;
        let input = input("", window, cx);
        set(&input, self.row_text(row)[col].clone(), window, cx);
        input.update(cx, |i, cx| i.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
            if this.edit.as_ref().is_none_or(|e| e.input != *input) {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => _ = this.finish_edit(false, cx),
                // Cambiar de aplicación también emite `Blur`, pero la celda conserva el foco.
                InputEvent::Blur if !input.focus_handle(cx).is_focused(window) => _ = this.finish_edit(true, cx),
                _ => {}
            }
        });
        self.edit = Some(CellEdit { row, col, input, _events: events });
        self.sync(cx);
    }

    /// Tipo elegido en el desplegable de la fila nueva (`None`) o de una existente.
    fn choose(&mut self, row: Option<usize>, choice: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = row else {
            if self.tab == RECORDS {
                self.kind = Kind::ALL[choice];
            } else {
                self.asset_type = AssetType::ALL[choice];
                set(&self.asset[3], self.asset_type.default_rate().to_string(), window, cx);
            }
            return self.sync(cx);
        };
        let Some(row) = self.settle(row, cx) else { return };
        let first = self.row_text(row).swap_remove(0);
        match self.changed(row, 0, first, Some(choice)) {
            Ok(new) => _ = self.commit(new, "Guardado.", cx),
            Err(e) => self.fail(e, cx),
        }
    }

    /// Cuenta o categoría elegida en el desplegable de una fila.
    fn pick(&mut self, row: usize, col: usize, value: String, cx: &mut Context<Self>) {
        let Some(row) = self.settle(row, cx) else { return };
        match self.changed(row, col, value, None) {
            Ok(new) => _ = self.commit(new, "Guardado.", cx),
            Err(e) => self.fail(e, cx),
        }
    }

    /// El primer clic pide confirmación; el segundo borra.
    fn delete(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(row) = self.settle(row, cx) else { return };
        if self.confirm_delete != Some(row) {
            self.confirm_delete = Some(row);
            return self.sync(cx);
        }
        let mut new = self.data.clone();
        if self.tab == RECORDS {
            new.records.remove(row);
        } else {
            new.assets.remove(row);
        }
        self.commit(new, "Borrado.", cx);
        self.sync(cx);
    }

    fn export(&mut self, excel: bool, cx: &mut Context<Self>) {
        self.finish_edit(true, cx);
        let projection = projection_sheet(&self.projection(cx).unwrap_or_default());
        let mut sheets = vec![
            records_sheet(&self.data),
            accounts_sheet(&self.data),
            assets_sheet(&self.data, today()),
            projection,
        ];
        let (name, extension) = if excel {
            ("fortune".to_string(), "xlsx")
        } else {
            sheets = vec![sheets.swap_remove(self.tab)];
            (sheets[0].name.to_lowercase(), "csv")
        };
        let home = std::env::var_os("USERPROFILE").map_or_else(|| PathBuf::from("."), PathBuf::from);
        let chosen = cx.prompt_for_new_path(&home.join("Documents"), Some(&format!("{name}-{}.{extension}", today())));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut path))) = chosen.await else { return };
            if path.extension().is_none() {
                path.set_extension(extension);
            }
            let result = if excel {
                write_xlsx(&path, &sheets).map_err(|e| e.to_string())
            } else {
                std::fs::write(&path, to_csv(&sheets[0])).map_err(|e| e.to_string())
            };
            let status = match result {
                Ok(()) => format!("Exportado a {}", path.display()),
                Err(e) => format!("No se pudo exportar: {e}"),
            };
            this.update(cx, |this, cx| {
                this.status = status;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

}

/// Input de la proyección: recalcula al escribir y guarda al salir o con Enter.
fn plan_input(value: String, window: &mut Window, cx: &mut Context<Fortune>) -> Entity<InputState> {
    let field = input("", window, cx);
    set(&field, value, window, cx);
    cx.subscribe_in(&field, window, |this, _, event: &InputEvent, _, cx| match event {
        InputEvent::Change => {
            this.plan_touched = true;
            this.recompute(cx);
        }
        InputEvent::Blur | InputEvent::PressEnter { .. } => this.save_scenario(cx),
        _ => {}
    })
    .detach();
    field
}

fn field(label: &'static str, state: &Entity<InputState>, width: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .w(px(width))
        .child(div().text_sm().child(label))
        .child(Input::new(state).aria_label(label))
}

fn stat(label: &'static str, cents: i64, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .px_4()
        .py_2()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .child(div().text_sm().text_color(cx.theme().muted_foreground).child(label))
        .child(div().text_xl().child(format!("{} €", money(cents))))
}

fn row() -> Div {
    div().flex().flex_wrap().items_end().gap_2()
}

impl Fortune {
    fn projection_panel(&self, cx: &mut Context<Self>) -> Div {
        let habits = self.data.habits(today());
        let hint = match self.projection(cx) {
            Err(e) => e,
            Ok(_) if habits.source.is_empty() => "Sin ingresos en los últimos 12 meses: escribe las cifras.".into(),
            Ok(_) => format!("Tu fuente habitual es «{}». Importes en euros de hoy, salvo el precio de la vivienda. Líquido en rojo: no te llega el dinero.", habits.source),
        };

        // Botones para añadir filas: (bloque, texto, valores iniciales).
        let next = (chrono::Datelike::year(&today()) + 1).to_string();
        let presets: [(usize, &'static str, Vec<&str>); 6] = [
            (0, "+ Inversión", vec!["Inversión", "0", "0", "5"]),
            (0, "+ Acciones", vec!["Acciones", "0", "0", "7"]),
            (0, "+ Cuenta remunerada", vec!["Cuenta remunerada", "0", "0", "2,5"]),
            (1, "+ Hipoteca fija", vec![&next, "200.000", "40.000", "10", "3", "30", "0", "2", "", "", "", ""]),
            (1, "+ Hipoteca variable", vec![&next, "200.000", "40.000", "10", "2,5", "30", "0", "2", "1", "2,5", "0,8", "0"]),
            (2, "+ Año sabático", vec![&next, "12", "0", ""]),
        ];

        let mut body = div().flex().flex_col().gap_2().child(
            row()
                .children(BASE_LABELS.iter().zip(&self.plan).map(|(label, state)| field(label, state, 165.)))
                .child(
                    Button::new("prefill")
                        .outline()
                        .label("Usar mis datos")
                        .on_click(cx.listener(|this, _, window, cx| this.prefill_plan(window, cx))),
                ),
        );
        for (s, (title, labels)) in SECTIONS.iter().enumerate() {
            let buttons = presets.iter().enumerate().filter(|(_, p)| p.0 == s).map(|(i, (_, label, values))| {
                let values: Vec<String> = values.iter().map(|v| v.to_string()).collect();
                Button::new(("preset", i))
                    .outline()
                    .small()
                    .label(*label)
                    .on_click(cx.listener(move |this, _, window, cx| this.add_row(s, &values, window, cx)))
            });
            body = body.child(row().child(div().w(px(120.)).child(*title)).children(buttons));
            for (r, fields) in self.sections[s].iter().enumerate() {
                body = body.child(
                    row()
                        .children(labels.iter().zip(fields).map(|(label, state)| field(label, state, 145.)))
                        .child(
                            Button::new(("remove", s * 100 + r))
                                .ghost()
                                .label("Quitar")
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_row(s, r, cx))),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().id("assumptions").max_h(px(340.)).overflow_y_scroll().child(body))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(hint))
    }
}

impl Render for Fortune {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.data.totals();
        let assets = self.data.assets_value(today());
        let (income, expense) = self.data.month_flow(today());

        let hint = |text: String| div().text_sm().text_color(cx.theme().muted_foreground).child(text);
        let how = "Fila superior: registro nuevo (Enter añade). Clic en una celda para editarla (Enter guarda, Esc cancela).";
        let panel = match self.tab {
            RECORDS => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().w(px(320.)).child(Input::new(&self.search).aria_label("Buscar")))
                .child(hint(how.to_string()))
                .child(hint(format!("{}: {}", self.kind.label(), self.kind.help()))),
            ASSETS => div()
                .flex()
                .flex_col()
                .child(hint(how.to_string()))
                .child(hint("Las deudas se escriben en positivo y restan.".to_string())),
            PROJECTION => self.projection_panel(cx),
            _ => div(),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .p_3()
            .gap_3()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                row()
                    .child(stat("Patrimonio total", total.cash + total.invested + assets, cx))
                    .child(stat("Líquido", total.cash, cx))
                    .child(stat("Invertido", total.invested, cx))
                    .child(stat("No líquido (neto)", assets, cx))
                    .child(stat("Ingresos del mes", income, cx))
                    .child(stat("Gastos del mes", expense, cx)),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        TabBar::new("tabs")
                            .segmented()
                            .selected_index(self.tab)
                            .children(["Movimientos", "Cuentas", "No líquido", "Proyección"])
                            .on_click(cx.listener(|this, &tab: &usize, window, cx| {
                                this.finish_edit(true, cx);
                                this.confirm_delete = None;
                                this.sync(cx);
                                this.tab = tab;
                                if tab == PROJECTION && this.data.scenario.is_none() && !this.plan_touched {
                                    let scenario = this.data.default_scenario(today());
                                    this.load_scenario(&scenario, window, cx);
                                }
                            })),
                    )
                    .child(
                        row()
                            .child(
                                Button::new("xlsx")
                                    .outline()
                                    .label("Exportar Excel (todo)")
                                    .on_click(cx.listener(|this, _, _, cx| this.export(true, cx))),
                            )
                            .child(
                                Button::new("csv")
                                    .outline()
                                    .label("Exportar CSV (esta pestaña)")
                                    .on_click(cx.listener(|this, _, _, cx| this.export(false, cx))),
                            ),
                    ),
            )
            .child(panel)
            .child(div().flex_1().min_h(px(160.)).child(DataTable::new(&self.tables[self.tab]).stripe(true)))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(self.status.clone()))
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("Fortune".into()), ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx))),
            ..Default::default()
        };
        open_window(options, cx, |window, cx| cx.new(|cx| Fortune::new(window, cx))).detach_and_log_err(cx);
    });
}

#[cfg(test)]
mod tests {
    use super::{Data, Fortune, load, set};
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn editing_in_the_table(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(Fortune::new);
        let path = std::env::temp_dir().join(format!("fortune-ui-{}", std::process::id())).join("data.json");
        app.update_in(cx, |this, window, cx| {
            (this.path, this.data, this.writable) = (path.clone(), Data::default(), true);
            set(&this.record[1], "BBVA", window, cx);
            set(&this.record[4], "10", window, cx);
            this.record[4].update(cx, |i, cx| i.focus(window, cx));
        });
        // Sin ventana activa GPUI no emite eventos de foco.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        app.update(cx, |this, _| assert_eq!(this.data.records.len(), 1, "{}", this.status));

        // Abre una celda, escribe y deja el foco puesto.
        let type_in = |cx: &mut gpui_kit::VisualTestContext, col: usize, text: &'static str| {
            app.update_in(cx, |this, window, cx| {
                this.start_edit(0, col, window, cx);
                let input = this.edit.as_ref().unwrap().input.clone();
                set(&input, text, window, cx);
            });
            cx.run_until_parked();
        };

        type_in(cx, 5, "25");
        cx.simulate_keystrokes("enter");
        app.update(cx, |this, _| assert_eq!((this.data.records[0].cents, this.edit.is_none()), (2_500, true)));

        type_in(cx, 2, "Otra");
        cx.simulate_keystrokes("escape");
        app.update(cx, |this, _| assert_eq!((this.data.records[0].account.as_str(), this.edit.is_none()), ("BBVA", true)));

        // Salir de la celda guarda.
        type_in(cx, 4, "hola");
        cx.update(|window, cx| window.blur(cx));
        cx.run_until_parked();
        app.update(cx, |this, _| assert_eq!(this.data.records[0].note, "hola"));

        // Un valor no válido se descarta al pasar a otra celda.
        type_in(cx, 5, "abc");
        type_in(cx, 3, "Luz");
        cx.simulate_keystrokes("enter");
        assert_eq!(load(&path).unwrap().records[0].cents, 2_500);
        assert_eq!(load(&path).unwrap().records[0].category, "Luz");

        app.update(cx, |this, cx| this.pick(0, 3, "Agua".into(), cx));
        assert_eq!(load(&path).unwrap().records[0].category, "Agua");

        // Añadir y quitar una hipoteca se guarda y recalcula.
        app.update_in(cx, |this, window, cx| {
            this.tab = super::PROJECTION;
            let row = ["2030", "1.000", "0", "0", "3", "10", "0", "0"].map(String::from);
            this.add_row(1, &row, window, cx);
            assert!(this.projection(cx).is_ok(), "{:?}", this.projection(cx).err());
        });
        cx.run_until_parked();
        assert_eq!(load(&path).unwrap().scenario.unwrap().mortgages.len(), 1);
        app.update(cx, |this, cx| this.remove_row(1, 0, cx));
        assert!(load(&path).unwrap().scenario.unwrap().mortgages.is_empty());
        app.update(cx, |this, _| this.tab = super::RECORDS);

        app.update(cx, |this, cx| this.delete(0, cx));
        app.update(cx, |this, cx| this.delete(0, cx));
        assert!(load(&path).unwrap().records.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
