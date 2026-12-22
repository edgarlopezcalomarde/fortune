//! Modelo, cálculos, guardado y exportación. Sin nada de interfaz.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Months, NaiveDate};
use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Kind {
    Ingreso,
    Gasto,
    Inversion,
    Rendimiento,
    Ajuste,
    Reembolso,
}

impl Kind {
    pub const ALL: [Kind; 6] =
        [Kind::Ingreso, Kind::Gasto, Kind::Reembolso, Kind::Inversion, Kind::Rendimiento, Kind::Ajuste];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Ingreso => "Ingreso",
            Kind::Gasto => "Gasto",
            Kind::Inversion => "Inversión",
            Kind::Rendimiento => "Rendimiento",
            Kind::Ajuste => "Saldo/Ajuste",
            Kind::Reembolso => "Reembolso",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Kind::Ingreso => "Dinero que entra en la cuenta.",
            Kind::Gasto => "Dinero que sale de la cuenta.",
            Kind::Inversion => "Pasa de líquido a invertido. En negativo: retirada o venta.",
            Kind::Rendimiento => "Sube (o baja, en negativo) el valor de lo invertido.",
            Kind::Ajuste => "Saldo inicial o traspaso entre cuentas (+/-). No cuenta como ingreso ni gasto.",
            Kind::Reembolso => "Te devuelven parte de un gasto (p. ej. un Bizum de una cena). Resta de tus gastos.",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Record {
    pub date: NaiveDate,
    pub kind: Kind,
    pub account: String,
    pub category: String,
    pub note: String,
    pub cents: i64,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum AssetType {
    Vivienda,
    Terreno,
    Vehiculo,
    Pensiones,
    Empresa,
    Coleccion,
    Otro,
    Deuda,
}

impl AssetType {
    pub const ALL: [AssetType; 8] = [
        AssetType::Vivienda,
        AssetType::Terreno,
        AssetType::Vehiculo,
        AssetType::Pensiones,
        AssetType::Empresa,
        AssetType::Coleccion,
        AssetType::Otro,
        AssetType::Deuda,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AssetType::Vivienda => "Vivienda",
            AssetType::Terreno => "Terreno",
            AssetType::Vehiculo => "Vehículo",
            AssetType::Pensiones => "Plan de pensiones",
            AssetType::Empresa => "Participación empresa",
            AssetType::Coleccion => "Colección/Arte/Joyas",
            AssetType::Otro => "Otro",
            AssetType::Deuda => "Deuda/Hipoteca",
        }
    }

    /// Variación anual por defecto en %. Orientativa y editable por bien.
    pub fn default_rate(self) -> f64 {
        match self {
            AssetType::Vivienda => 3.0,
            AssetType::Terreno | AssetType::Coleccion => 2.0,
            AssetType::Vehiculo => -15.0,
            AssetType::Pensiones => 4.0,
            AssetType::Empresa | AssetType::Otro | AssetType::Deuda => 0.0,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub kind: AssetType,
    /// Fecha a la que corresponde `cents`.
    pub date: NaiveDate,
    pub cents: i64,
    /// % anual.
    pub rate: f64,
}

impl Asset {
    /// Valor estimado en `at`. Las deudas restan.
    pub fn value_at(&self, at: NaiveDate) -> i64 {
        let years = (at - self.date).num_days().max(0) as f64 / 365.25;
        let v = (self.cents as f64 * (1.0 + self.rate / 100.0).powf(years)).round() as i64;
        if self.kind == AssetType::Deuda { -v } else { v }
    }
}

impl Record {
    /// Valida lo tecleado: fecha, cuenta, categoría, nota e importe.
    pub fn parse([date, account, category, note, amount]: [&str; 5], kind: Kind) -> Result<Record, &'static str> {
        let cents = parse_money(amount).filter(|v| *v != 0).ok_or("Importe no válido.")?;
        if cents < 0 && matches!(kind, Kind::Ingreso | Kind::Gasto | Kind::Reembolso) {
            return Err("Ingresos, gastos y reembolsos van en positivo.");
        }
        if account.trim().is_empty() {
            return Err("Falta la cuenta.");
        }
        Ok(Record {
            date: parse_date(date).ok_or("Fecha no válida (dd/mm/aaaa).")?,
            kind,
            account: account.trim().into(),
            category: category.trim().into(),
            note: note.trim().into(),
            cents,
        })
    }
}

impl Asset {
    /// Valida lo tecleado: nombre, fecha, valor y % anual.
    pub fn parse([name, date, value, rate]: [&str; 4], kind: AssetType, today: NaiveDate) -> Result<Asset, &'static str> {
        if name.trim().is_empty() {
            return Err("Falta el nombre.");
        }
        Ok(Asset {
            name: name.trim().into(),
            kind,
            date: parse_date(date).filter(|d| *d <= today).ok_or("Fecha no válida o futura.")?,
            cents: parse_money(value).filter(|v| *v >= 0).ok_or("Valor no válido (en positivo).")?,
            rate: parse_number(rate).filter(|v| (-100.0..=100.0).contains(v)).ok_or("% anual no válido.")?,
        })
    }
}

#[derive(Default, Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Data {
    pub records: Vec<Record>,
    pub assets: Vec<Asset>,
    /// Supuestos de la proyección; `None` mientras no se toquen.
    #[serde(default)]
    pub scenario: Option<Scenario>,
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct Balance {
    pub cash: i64,
    pub invested: i64,
}

impl Data {
    /// Añade (`None`) o sustituye un movimiento, del más reciente al más antiguo.
    pub fn put_record(&mut self, index: Option<usize>, mut record: Record) {
        let old = index.map(|i| self.records.remove(i));
        // Sin contar el sustituido, para poder corregir las mayúsculas de una cuenta.
        record.account = self.canonical_account(&record.account);
        match (index, old) {
            // Misma fecha: la fila no salta de sitio.
            (Some(i), Some(old)) if old.date == record.date => self.records.insert(i, record),
            _ => {
                self.records.insert(0, record);
                self.records.sort_by_key(|r| std::cmp::Reverse(r.date));
            }
        }
    }

    pub fn accounts(&self) -> BTreeMap<&str, Balance> {
        let mut map: BTreeMap<&str, Balance> = BTreeMap::new();
        for r in &self.records {
            let b = map.entry(&r.account).or_default();
            match r.kind {
                Kind::Ingreso | Kind::Ajuste | Kind::Reembolso => b.cash += r.cents,
                Kind::Gasto => b.cash -= r.cents,
                Kind::Inversion => {
                    b.cash -= r.cents;
                    b.invested += r.cents;
                }
                Kind::Rendimiento => b.invested += r.cents,
            }
        }
        map
    }

    pub fn totals(&self) -> Balance {
        self.accounts().values().fold(Balance::default(), |a, b| Balance {
            cash: a.cash + b.cash,
            invested: a.invested + b.invested,
        })
    }

    pub fn assets_value(&self, at: NaiveDate) -> i64 {
        self.assets.iter().map(|a| a.value_at(at)).sum()
    }

    /// Ingreso y gasto (neto de reembolsos) del mes natural de `today`.
    pub fn month_flow(&self, today: NaiveDate) -> (i64, i64) {
        let month = |k: Kind| -> i64 {
            self.records
                .iter()
                .filter(|r| r.kind == k && r.date.year() == today.year() && r.date.month() == today.month())
                .map(|r| r.cents)
                .sum()
        };
        (month(Kind::Ingreso), month(Kind::Gasto) - month(Kind::Reembolso))
    }

    /// Reutiliza la grafía de una cuenta existente ("bbva" -> "BBVA").
    pub fn canonical_account(&self, name: &str) -> String {
        let name = name.trim();
        self.records
            .iter()
            .find(|r| r.account.to_lowercase() == name.to_lowercase())
            .map_or_else(|| name.to_string(), |r| r.account.clone())
    }

    /// Medias mensuales de los últimos 12 meses.
    pub fn habits(&self, today: NaiveDate) -> Habits {
        let from = today.checked_sub_months(Months::new(12)).unwrap_or(today);
        let mut months = BTreeSet::new();
        let mut income: BTreeMap<&str, i64> = BTreeMap::new();
        let mut expense = 0;
        for r in self.records.iter().filter(|r| r.date > from && r.date <= today) {
            match r.kind {
                Kind::Ingreso => *income.entry(&r.category).or_default() += r.cents,
                Kind::Gasto => expense += r.cents,
                Kind::Reembolso => expense -= r.cents,
                _ => continue,
            }
            months.insert((r.date.year(), r.date.month()));
        }
        let n = months.len().max(1) as i64;
        let total: i64 = income.values().sum();
        let (source, main) = income.into_iter().max_by_key(|(_, v)| *v).unwrap_or(("", 0));
        Habits { source: source.to_string(), main: main / n, other: (total - main) / n, expense: (expense / n).max(0) }
    }

    /// Escenario de partida, sacado de los movimientos.
    pub fn default_scenario(&self, today: NaiveDate) -> Scenario {
        let h = self.habits(today);
        Scenario {
            base: [money(h.main), money(h.other), money(h.expense), "2".into(), "2".into(), "20".into()],
            invest: vec![vec!["Fondo indexado".into(), money(self.totals().invested.max(0)), "50".into(), "5".into()]],
            mortgages: Vec::new(),
            sabbaticals: Vec::new(),
        }
    }
}

pub struct Habits {
    /// Categoría que más ingresa.
    pub source: String,
    pub main: i64,
    pub other: i64,
    pub expense: i64,
}

// ---------- Proyección ----------

/// Lo tecleado en la pestaña de proyección, tal cual.
#[derive(Default, Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Scenario {
    /// Ingreso principal, otros ingresos, gasto, subida %, inflación %, años.
    pub base: [String; 6],
    /// Nombre, capital actual, % del ahorro, rentabilidad %.
    pub invest: Vec<Vec<String>>,
    /// Año, precio, entrada, gastos %, interés %, plazo, alquiler ahorrado, revalorización %,
    /// años a tipo fijo (vacío: todo fijo), Euríbor %, diferencial %, cambio anual del Euríbor.
    pub mortgages: Vec<Vec<String>>,
    /// Año, meses, ingreso durante, gasto durante (vacío: el habitual).
    pub sabbaticals: Vec<Vec<String>>,
}

struct Bucket {
    value: f64,
    pct: f64,
    rate: f64,
}

struct Mortgage {
    year: i32,
    price: f64,
    down: f64,
    costs_pct: f64,
    interest: f64,
    years: u32,
    rent: f64,
    growth: f64,
    variable: Option<Variable>,
}

struct Variable {
    fixed_years: u32,
    euribor: f64,
    spread: f64,
    /// Puntos que sube (o baja) el Euríbor cada año desde la compra.
    change: f64,
}

impl Mortgage {
    /// Interés anual del año `year` de la hipoteca (0 = el primero).
    fn rate_in(&self, year: u32) -> f64 {
        match &self.variable {
            Some(v) if year >= v.fixed_years => (v.euribor + v.change * year as f64 + v.spread).max(0.0),
            _ => self.interest,
        }
    }
}

struct Sabbatical {
    year: i32,
    months: i32,
    income: f64,
    expense: Option<f64>,
}

/// El escenario ya validado. Importes en céntimos.
pub struct Plan {
    income: f64,
    other: f64,
    expense: f64,
    raise_pct: f64,
    inflation_pct: f64,
    years: u32,
    invest: Vec<Bucket>,
    mortgages: Vec<Mortgage>,
    sabbaticals: Vec<Sabbatical>,
}

impl Scenario {
    pub fn plan(&self, data: &Data, today: NaiveDate) -> Result<Plan, String> {
        fn money_of(text: &str, what: &str) -> Result<f64, String> {
            parse_money(text).filter(|v| *v >= 0).map(|v| v as f64).ok_or(format!("Revisa «{what}»."))
        }
        fn number(text: &str, min: f64, max: f64, what: &str) -> Result<f64, String> {
            parse_number(text)
                .filter(|v| (min..=max).contains(v))
                .ok_or(format!("Revisa «{what}» (entre {min} y {max})."))
        }
        fn at(row: &[String], i: usize) -> &str {
            row.get(i).map_or("", String::as_str)
        }
        // Un año se escribe sin separador de miles.
        let year = |text: &str, what: &str| number(text, today.year() as f64, 2200.0, what).map(|y| y as i32);

        let [income, other, expense, raise, inflation, years] = &self.base;
        let mut invest = Vec::new();
        for row in &self.invest {
            invest.push(Bucket {
                value: money_of(at(row, 1), "capital actual")?,
                pct: number(at(row, 2), 0.0, 100.0, "% del ahorro")?,
                rate: number(at(row, 3), -50.0, 50.0, "rentabilidad")?,
            });
        }
        if invest.iter().map(|b| b.pct).sum::<f64>() > 100.0 {
            return Err("Los % del ahorro suman más de 100.".into());
        }
        let now = data.totals();
        if invest.iter().map(|b| b.value).sum::<f64>() > (now.cash + now.invested).max(0) as f64 {
            return Err("El capital de las inversiones supera tu líquido más invertido.".into());
        }
        let mut mortgages = Vec::new();
        for row in &self.mortgages {
            let price = money_of(at(row, 1), "precio vivienda")?;
            let down = money_of(at(row, 2), "entrada")?;
            if down > price {
                return Err("La entrada supera el precio.".into());
            }
            mortgages.push(Mortgage {
                year: year(at(row, 0), "año de compra")?,
                price,
                down,
                costs_pct: number(at(row, 3), 0.0, 30.0, "gastos de compra")?,
                interest: number(at(row, 4), 0.0, 30.0, "interés")?,
                years: number(at(row, 5), 1.0, 50.0, "plazo")? as u32,
                rent: money_of(at(row, 6), "alquiler que ahorras")?,
                growth: number(at(row, 7), -20.0, 20.0, "revalorización")?,
                variable: match at(row, 8).trim() {
                    "" => None,
                    fixed => Some(Variable {
                        fixed_years: number(fixed, 0.0, 50.0, "años a tipo fijo")? as u32,
                        euribor: number(at(row, 9), -2.0, 20.0, "Euríbor")?,
                        spread: number(at(row, 10), 0.0, 10.0, "diferencial")?,
                        change: match at(row, 11).trim() {
                            "" => 0.0,
                            text => number(text, -2.0, 2.0, "cambio anual del Euríbor")?,
                        },
                    }),
                },
            });
        }
        let mut sabbaticals = Vec::new();
        for row in &self.sabbaticals {
            sabbaticals.push(Sabbatical {
                year: year(at(row, 0), "año sabático")?,
                months: number(at(row, 1), 1.0, 120.0, "meses")? as i32,
                income: money_of(at(row, 2), "ingreso en el sabático")?,
                expense: match at(row, 3).trim() {
                    "" => None,
                    text => Some(money_of(text, "gasto en el sabático")?),
                },
            });
        }
        Ok(Plan {
            income: money_of(income, "ingreso principal")?,
            other: money_of(other, "otros ingresos")?,
            expense: money_of(expense, "gasto mensual")?,
            raise_pct: number(raise, -50.0, 50.0, "subida ingresos")?,
            inflation_pct: number(inflation, -50.0, 50.0, "inflación")?,
            years: number(years, 1.0, 60.0, "años")? as u32,
            invest,
            mortgages,
            sabbaticals,
        })
    }
}

/// Cuota mensual (sistema francés).
pub fn monthly_payment(principal: f64, annual_pct: f64, months: u32) -> f64 {
    let r = annual_pct / 1200.0;
    if r == 0.0 {
        principal / months as f64
    } else {
        principal * r / (1.0 - (1.0 + r).powi(-(months as i32)))
    }
}

pub struct YearRow {
    pub year: i32,
    pub saved: i64,
    /// Cuota mensual de las hipotecas simuladas al final del año.
    pub payment: i64,
    pub cash: i64,
    pub invested: i64,
    pub assets: i64,
    /// Capital pendiente de las hipotecas simuladas.
    pub debt: i64,
    pub total: i64,
    /// Total en euros de hoy.
    pub real: i64,
}

pub fn project(data: &Data, mut plan: Plan, today: NaiveDate) -> Vec<YearRow> {
    let now = data.totals();
    let mut cash = (now.cash + now.invested) as f64 - plan.invest.iter().map(|b| b.value).sum::<f64>();
    let mut saved = 0.0;
    // Mes (1 = el que viene) en que cae enero del año indicado.
    let start = |year: i32| ((year - today.year()) * 12 + 1 - today.month() as i32).max(1);
    // (deuda, cuota, meses restantes, interés) de cada hipoteca.
    let mut loans = vec![(0.0_f64, 0.0_f64, 0_u32, 0.0_f64); plan.mortgages.len()];
    let mut rows = Vec::new();

    for m in 1..=plan.years as i32 * 12 {
        let year = (m - 1) / 12;
        let inflation = (1.0 + plan.inflation_pct / 100.0).powi(year);
        let mut income = plan.income * (1.0 + plan.raise_pct / 100.0).powi(year);
        let mut expense = plan.expense * inflation;
        for s in &plan.sabbaticals {
            if (start(s.year)..start(s.year) + s.months).contains(&m) {
                income = s.income * inflation;
                expense = s.expense.map_or(expense, |e| e * inflation);
            }
        }

        let (mut payment, mut debt, mut houses) = (0.0, 0.0, 0.0);
        for (h, loan) in plan.mortgages.iter().zip(&mut loans) {
            let since = m - start(h.year);
            if since < 0 {
                continue;
            }
            if since == 0 {
                cash -= h.down + h.price * h.costs_pct / 100.0;
                *loan = (h.price - h.down, 0.0, h.years * 12, 0.0);
            }
            if loan.2 > 0 {
                // Revisión anual de la cuota sobre lo pendiente.
                if since % 12 == 0 {
                    loan.3 = h.rate_in(since as u32 / 12);
                    loan.1 = monthly_payment(loan.0, loan.3, loan.2);
                }
                loan.0 -= loan.1 - loan.0 * loan.3 / 1200.0;
                loan.2 -= 1;
                payment += loan.1;
            }
            expense -= h.rent * inflation;
            debt += loan.0.max(0.0);
            houses += h.price * (1.0 + h.growth / 100.0).powf(since as f64 / 12.0);
        }

        let savings = income + plan.other * inflation - expense.max(0.0) - payment;
        saved += savings;
        cash += savings;
        for b in &mut plan.invest {
            b.value *= (1.0 + b.rate / 100.0).powf(1.0 / 12.0);
            let add = savings.max(0.0) * b.pct / 100.0;
            b.value += add;
            cash -= add;
        }
        // Sin líquido se rescata de las inversiones, en el orden en que están.
        for b in &mut plan.invest {
            let take = (-cash).clamp(0.0, b.value.max(0.0));
            b.value -= take;
            cash += take;
        }

        if m % 12 == 0 {
            let at = today.checked_add_months(Months::new(m as u32)).unwrap_or(today);
            let invested: f64 = plan.invest.iter().map(|b| b.value).sum();
            let assets = data.assets_value(at) as f64 + houses;
            let total = cash + invested + assets - debt;
            rows.push(YearRow {
                year: at.year(),
                saved: saved.round() as i64,
                payment: payment.round() as i64,
                cash: cash.round() as i64,
                invested: invested.round() as i64,
                assets: assets.round() as i64,
                debt: debt.round() as i64,
                total: total.round() as i64,
                real: (total / (1.0 + plan.inflation_pct / 100.0).powi(m / 12)).round() as i64,
            });
        }
    }
    rows
}

// ---------- Formato y lectura ----------

/// 123456 -> "1.234,56"
pub fn money(cents: i64) -> String {
    let abs = cents.unsigned_abs();
    let int = (abs / 100).to_string();
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(c);
    }
    format!("{}{grouped},{:02}", if cents < 0 { "-" } else { "" }, abs % 100)
}

/// Acepta "1.234,56", "1234,56", "1234.56" y "1.234".
pub fn parse_number(s: &str) -> Option<f64> {
    let s: String = s.chars().filter(|c| !c.is_whitespace() && *c != '€' && *c != '%').collect();
    let thousands = s.matches('.').count() > 1
        || s.rsplit_once('.').is_some_and(|(a, b)| b.len() == 3 && a.trim_start_matches('-') != "0");
    let s = if s.contains(',') {
        s.replace('.', "").replace(',', ".")
    } else if thousands {
        s.replace('.', "")
    } else {
        s
    };
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

pub fn parse_money(s: &str) -> Option<i64> {
    // El tope evita desbordes al sumar.
    parse_number(s).filter(|v| v.abs() <= 1e12).map(|v| (v * 100.0).round() as i64)
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    let format = if s.contains('/') { "%d/%m/%Y" } else { "%Y-%m-%d" };
    NaiveDate::parse_from_str(s, format).ok().filter(|d| (1900..=2200).contains(&d.year()))
}

pub fn date_text(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

// ---------- Tablas (las usan la interfaz y la exportación) ----------

#[derive(Clone, Debug)]
pub enum Cell {
    Text(String),
    Date(NaiveDate),
    Money(i64),
    Num(f64),
}

impl Cell {
    pub fn show(&self) -> String {
        match self {
            Cell::Text(s) => s.clone(),
            Cell::Date(d) => date_text(*d),
            Cell::Money(c) => money(*c),
            Cell::Num(n) => n.to_string().replace('.', ","),
        }
    }

    pub fn cmp(&self, other: &Cell) -> std::cmp::Ordering {
        match (self, other) {
            (Cell::Date(a), Cell::Date(b)) => a.cmp(b),
            (Cell::Money(a), Cell::Money(b)) => a.cmp(b),
            (Cell::Num(a), Cell::Num(b)) => a.total_cmp(b),
            _ => self.show().to_lowercase().cmp(&other.show().to_lowercase()),
        }
    }
}

pub struct Sheet {
    pub name: &'static str,
    pub headers: &'static [&'static str],
    pub rows: Vec<Vec<Cell>>,
}

fn text(s: &str) -> Cell {
    Cell::Text(s.to_string())
}

/// Filas en el mismo orden que `data.records`.
pub fn records_sheet(data: &Data) -> Sheet {
    Sheet {
        name: "Movimientos",
        headers: &["Fecha", "Tipo", "Cuenta", "Categoría", "Nota", "Importe"],
        rows: data
            .records
            .iter()
            .map(|r| {
                vec![
                    Cell::Date(r.date),
                    text(r.kind.label()),
                    text(&r.account),
                    text(&r.category),
                    text(&r.note),
                    Cell::Money(r.cents),
                ]
            })
            .collect(),
    }
}

pub fn accounts_sheet(data: &Data) -> Sheet {
    Sheet {
        name: "Cuentas",
        headers: &["Cuenta", "Líquido", "Invertido", "Total"],
        rows: data
            .accounts()
            .into_iter()
            .map(|(name, b)| {
                vec![text(name), Cell::Money(b.cash), Cell::Money(b.invested), Cell::Money(b.cash + b.invested)]
            })
            .collect(),
    }
}

/// Filas en el mismo orden que `data.assets`.
pub fn assets_sheet(data: &Data, today: NaiveDate) -> Sheet {
    Sheet {
        name: "No líquido",
        headers: &["Nombre", "Tipo", "Fecha", "Valor inicial", "% anual", "Valor hoy"],
        rows: data
            .assets
            .iter()
            .map(|a| {
                vec![
                    text(&a.name),
                    text(a.kind.label()),
                    Cell::Date(a.date),
                    Cell::Money(a.cents),
                    Cell::Num(a.rate),
                    Cell::Money(a.value_at(today)),
                ]
            })
            .collect(),
    }
}

pub fn projection_sheet(rows: &[YearRow]) -> Sheet {
    Sheet {
        name: "Proyección",
        headers: &[
            "Año",
            "Ahorro acumulado",
            "Cuota hipoteca/mes",
            "Líquido",
            "Invertido",
            "No líquido",
            "Deuda hipoteca",
            "Patrimonio",
            "En euros de hoy",
        ],
        rows: rows
            .iter()
            .map(|r| {
                let mut row = vec![Cell::Num(r.year as f64)];
                let amounts = [r.saved, r.payment, r.cash, r.invested, r.assets, r.debt, r.total, r.real];
                row.extend(amounts.map(Cell::Money));
                row
            })
            .collect(),
    }
}

/// CSV para Excel en español: BOM, `;` y coma decimal.
pub fn to_csv(sheet: &Sheet) -> String {
    fn field(s: &str) -> String {
        if s.contains([';', '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    }
    let mut out = String::from("\u{feff}");
    out += &sheet.headers.join(";");
    out += "\r\n";
    for row in &sheet.rows {
        let line: Vec<String> = row
            .iter()
            .map(|c| match c {
                // Que Excel no ejecute como fórmula un texto del usuario.
                Cell::Text(s) if s.starts_with(['=', '+', '-', '@', '\t', '\r']) => field(&format!("'{s}")),
                Cell::Money(v) => money(*v).replace('.', ""),
                other => field(&other.show()),
            })
            .collect();
        out += &line.join(";");
        out += "\r\n";
    }
    out
}

pub fn write_xlsx(path: &Path, sheets: &[Sheet]) -> Result<(), rust_xlsxwriter::XlsxError> {
    let mut book = Workbook::new();
    let bold = Format::new().set_bold();
    let money_format = Format::new().set_num_format("#,##0.00");
    let date_format = Format::new().set_num_format("dd/mm/yyyy");
    for sheet in sheets {
        let ws = book.add_worksheet();
        ws.set_name(sheet.name)?;
        ws.set_freeze_panes(1, 0)?;
        for (c, header) in sheet.headers.iter().enumerate() {
            ws.write_string_with_format(0, c as u16, *header, &bold)?;
            ws.set_column_width(c as u16, 18)?;
        }
        for (r, row) in sheet.rows.iter().enumerate() {
            let r = r as u32 + 1;
            for (c, cell) in row.iter().enumerate() {
                let c = c as u16;
                match cell {
                    Cell::Text(s) => ws.write_string(r, c, s)?,
                    Cell::Num(n) => ws.write_number(r, c, *n)?,
                    Cell::Money(v) => ws.write_number_with_format(r, c, *v as f64 / 100.0, &money_format)?,
                    Cell::Date(d) => {
                        let date = ExcelDateTime::from_ymd(d.year() as u16, d.month() as u8, d.day() as u8)?;
                        ws.write_datetime_with_format(r, c, &date, &date_format)?
                    }
                };
            }
        }
    }
    book.save(path)
}

// ---------- Disco ----------

pub fn data_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
    base.join("fortune").join("data.json")
}

/// Sin archivo: datos vacíos. Archivo ilegible: error, para no machacarlo.
pub fn load(path: &Path) -> Result<Data, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Data::default()),
        Err(e) => Err(e.to_string()),
    }
}

/// Escritura atómica; la versión anterior queda en `data.bak`.
pub fn save(path: &Path, data: &Data) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(data)?)?;
    file.sync_all()?;
    drop(file);
    if path.exists() {
        std::fs::copy(path, path.with_extension("bak"))?;
    }
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        parse_date(s).unwrap()
    }

    fn rec(kind: Kind, cents: i64) -> Record {
        Record { date: day("10/11/2026"), kind, account: "Banco".into(), category: "Nómina".into(), note: String::new(), cents }
    }

    fn sample() -> Data {
        Data {
            records: vec![
                rec(Kind::Ajuste, 100_000),
                rec(Kind::Ingreso, 200_000),
                rec(Kind::Gasto, 50_000),
                rec(Kind::Inversion, 80_000),
                rec(Kind::Rendimiento, 1_000),
            ],
            assets: vec![],
            scenario: None,
        }
    }

    #[test]
    fn parsing() {
        for (s, cents) in [("1.234,56", 123456), ("1234.56", 123456), ("1.234", 123400), ("-5,5 €", -550), ("0.125", 13)] {
            assert_eq!(parse_money(s), Some(cents), "{s}");
        }
        assert_eq!(parse_money("abc"), None);
        assert_eq!(parse_money("inf"), None);
        assert_eq!(money(-123456789), "-1.234.567,89");
        assert_eq!(day("22/12/2026"), day("2026-12-22"));
        assert_eq!(parse_date("31/02/2026"), None);
    }

    #[test]
    fn balances_and_habits() {
        let data = sample();
        assert_eq!(data.totals(), Balance { cash: 170_000, invested: 81_000 });
        let h = data.habits(day("22/12/2026"));
        assert_eq!((h.source.as_str(), h.main, h.other, h.expense), ("Nómina", 200_000, 0, 50_000));
        assert_eq!(data.canonical_account(" banco "), "Banco");
    }

    #[test]
    fn editing_rows() {
        let mut data = sample();
        let r = Record::parse(["10/11/2026", " banco ", "Luz", "", "40"], Kind::Gasto).unwrap();
        data.put_record(Some(2), r);
        assert_eq!((data.records.len(), data.records[2].cents, data.records[2].account.as_str()), (5, 4_000, "Banco"));
        data.put_record(None, Record::parse(["01/12/2026", "Caja", "", "", "1"], Kind::Ingreso).unwrap());
        assert_eq!(data.records[0].account, "Caja");
        assert!(Record::parse(["10/11/2026", "Banco", "", "", "-1"], Kind::Gasto).is_err());
        assert!(Asset::parse(["Coche", "01/01/2030", "1", "0"], AssetType::Vehiculo, day("22/12/2026")).is_err());
    }

    #[test]
    fn asset_value() {
        let mut asset =
            Asset { name: "Piso".into(), kind: AssetType::Vivienda, date: day("01/01/2025"), cents: 10_000_000, rate: 10.0 };
        assert!((asset.value_at(day("01/01/2026")) - 11_000_000).abs() < 2_000);
        asset.kind = AssetType::Deuda;
        asset.rate = 0.0;
        assert_eq!(asset.value_at(day("01/01/2030")), -10_000_000);

    }

    fn scenario(years: &str) -> Scenario {
        Scenario {
            base: ["1000", "0", "400", "0", "0", years].map(String::from),
            invest: vec![["Fondo", "810", "50", "0"].map(String::from).to_vec()],
            ..Default::default()
        }
    }

    fn run(data: &Data, s: &Scenario) -> Vec<YearRow> {
        let today = day("22/12/2026");
        project(data, s.plan(data, today).unwrap(), today)
    }

    #[test]
    fn projection() {
        let data = sample();
        let rows = run(&data, &scenario("2"));
        assert_eq!(rows[1].total, 251_000 + 24 * 60_000);
        assert_eq!(rows[1].invested, 81_000 + 24 * 30_000);

        // Año sabático en 2027: sin sueldo, gasto habitual; se tira de las inversiones.
        let mut s = scenario("1");
        s.sabbaticals = vec![["2027", "12", "0", ""].map(String::from).to_vec()];
        let row = &run(&data, &s)[0];
        assert_eq!((row.cash, row.invested, row.total), (-229_000, 0, 251_000 - 12 * 40_000));
    }

    #[test]
    fn mortgage() {
        assert!((monthly_payment(150_000.0, 3.0, 360) - 632.41).abs() < 0.01);
        assert_eq!(monthly_payment(1_200.0, 0.0, 12), 100.0);

        let data = sample();
        let mut s = scenario("3");
        s.mortgages = vec![["2027", "1200", "0", "0", "0", "1", "0", "0"].map(String::from).to_vec()];
        let rows = run(&data, &s);
        // Se paga entera el primer año: la casa queda y la deuda no.
        assert_eq!((rows[0].debt, rows[0].assets), (0, 120_000));
        assert_eq!(rows[2].total, 251_000 + 36 * 60_000);

        s.mortgages[0][0] = "2020".into();
        assert!(s.plan(&data, day("22/12/2026")).is_err());
    }

    #[test]
    fn variable_mortgage() {
        let data = sample();
        let mut s = scenario("3");
        // 2 años al 3 % y después Euríbor 4 % + 1 %.
        s.mortgages =
            vec![["2027", "100000", "0", "0", "3", "30", "0", "0", "2", "4", "1", ""].map(String::from).to_vec()];
        let rows = run(&data, &s);
        let first = monthly_payment(10_000_000.0, 3.0, 360).round() as i64;
        assert_eq!((rows[0].payment, rows[1].payment), (first, first));
        let third = monthly_payment(rows[1].debt as f64, 5.0, 336);
        assert!((rows[2].payment as f64 - third).abs() < 2.0 && rows[2].payment > first);

        // El Euríbor sube medio punto al año desde la compra.
        s.mortgages[0][8] = "0".into();
        s.mortgages[0][11] = "0,5".into();
        let rows = run(&data, &s);
        assert_eq!(rows[0].payment, monthly_payment(10_000_000.0, 5.0, 360).round() as i64);
        assert!(rows[1].payment > rows[0].payment);

        s.mortgages[0][9] = String::new();
        assert!(s.plan(&data, day("22/12/2026")).is_err());
    }

    #[test]
    fn refunds_and_old_files() {
        let mut data = sample();
        data.records.push(rec(Kind::Reembolso, 10_000));
        assert_eq!(data.month_flow(day("15/11/2026")), (200_000, 40_000));
        assert_eq!(data.totals().cash, 180_000);
        // Un data.json anterior, sin escenario, se sigue leyendo.
        let old: Data = serde_json::from_str(r#"{"records":[],"assets":[]}"#).unwrap();
        assert_eq!(old, Data::default());
    }

    #[test]
    fn disk_and_export() {
        let dir = std::env::temp_dir().join(format!("fortune-test-{}", std::process::id()));
        let path = dir.join("data.json");
        assert_eq!(load(&path), Ok(Data::default()));
        let mut data = sample();
        data.records[0].note = "=1+1;\"x\"".into();
        save(&path, &data).unwrap();
        save(&path, &data).unwrap();
        assert_eq!(load(&path), Ok(data.clone()));
        assert!(path.with_extension("bak").exists());

        let csv = to_csv(&records_sheet(&data));
        assert!(csv.contains("\"'=1+1;\"\"x\"\"\";1000,00"), "{csv}");

        write_xlsx(&dir.join("t.xlsx"), &[records_sheet(&data), accounts_sheet(&data)]).unwrap();

        std::fs::write(&path, "{roto").unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
