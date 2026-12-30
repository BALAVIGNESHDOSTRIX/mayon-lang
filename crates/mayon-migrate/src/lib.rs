//! Python-to-Mayon AST-based transpiler (`mayon migrate`).

use std::collections::{HashMap, HashSet};

use rustpython_parser::{
    ast::{
        self, BoolOp, CmpOp, Constant, Expr, ExprAttribute, ExprCall, Mod, Operator, Stmt,
        UnaryOp,
    },
    parse, Mode,
};

#[derive(Debug, Clone)]
pub struct MigrationResult {
    pub mayon_code: String,
    pub report_md: String,
    pub static_fns: usize,
    pub dyn_fns: usize,
    pub lowered_stdlib_calls: usize,
    pub unmapped_imports: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarType {
    Int,
    Float,
    Str,
    Bool,
    Path,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StdlibMod {
    Os,
    OsPath,
    Pathlib,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StdlibSymbol {
    PathClass,
    OsPathExists,
    OsRemove,
    OsGetenv,
    TimeNow,
}

struct Transpiler {
    out_lines: Vec<String>,
    static_fns: usize,
    dyn_fns: usize,
    lowered_stdlib_calls: usize,
    unmapped_imports: Vec<String>,
    hints: Vec<String>,
    module_aliases: HashMap<String, StdlibMod>,
    symbol_aliases: HashMap<String, StdlibSymbol>,
    fn_return_types: HashMap<String, VarType>,
    local_vars: HashSet<String>,
    mutated_vars: HashSet<String>,
    var_types: HashMap<String, VarType>,
}

impl Transpiler {
    fn new() -> Self {
        Self {
            out_lines: Vec::new(),
            static_fns: 0,
            dyn_fns: 0,
            lowered_stdlib_calls: 0,
            unmapped_imports: Vec::new(),
            hints: Vec::new(),
            module_aliases: HashMap::new(),
            symbol_aliases: HashMap::new(),
            fn_return_types: HashMap::new(),
            local_vars: HashSet::new(),
            mutated_vars: HashSet::new(),
            var_types: HashMap::new(),
        }
    }

    fn emit(&mut self, indent: usize, line: impl AsRef<str>) {
        let pad = "    ".repeat(indent);
        self.out_lines.push(format!("{}{}", pad, line.as_ref()));
    }

    fn emit_blank(&mut self) {
        if self.out_lines.last().is_some_and(|l| !l.is_empty()) {
            self.out_lines.push(String::new());
        }
    }

    fn transpile_module(&mut self, stmts: &[Stmt]) {
        // First pass: record top-level function return types for type-aware print()
        for stmt in stmts {
            if let Stmt::FunctionDef(f) = stmt {
                let ret_ty = f
                    .returns
                    .as_deref()
                    .map(expr_to_vartype)
                    .unwrap_or(VarType::Unknown);
                self.fn_return_types.insert(f.name.to_string(), ret_ty);
            }
        }

        for (idx, stmt) in stmts.iter().enumerate() {
            let is_top_fn_or_class = matches!(
                stmt,
                Stmt::FunctionDef(_) | Stmt::AsyncFunctionDef(_) | Stmt::ClassDef(_)
            ) || is_main_guard(stmt);
            if idx > 0 && is_top_fn_or_class {
                self.emit_blank();
            }
            self.transpile_stmt(stmt, 0);
        }
    }

    fn transpile_stmt(&mut self, stmt: &Stmt, indent: usize) {
        match stmt {
            Stmt::Import(imp) => {
                for alias in &imp.names {
                    let mod_name = alias.name.as_str();
                    let bound_name = alias
                        .asname
                        .as_ref()
                        .map(|a| a.as_str())
                        .unwrap_or_else(|| mod_name.split('.').next().unwrap_or(mod_name));

                    match mod_name {
                        "os" => {
                            self.module_aliases.insert(bound_name.to_string(), StdlibMod::Os);
                            self.emit(indent, "# lowered natively via mayon-rt: os");
                        }
                        "os.path" => {
                            let key = alias
                                .asname
                                .as_ref()
                                .map(|a| a.as_str())
                                .unwrap_or("os.path");
                            self.module_aliases
                                .insert(key.to_string(), StdlibMod::OsPath);
                            self.emit(indent, "# lowered natively via mayon-rt: os.path");
                        }
                        "pathlib" => {
                            self.module_aliases
                                .insert(bound_name.to_string(), StdlibMod::Pathlib);
                            self.emit(indent, "# lowered natively via mayon-rt: pathlib");
                        }
                        "time" => {
                            self.module_aliases
                                .insert(bound_name.to_string(), StdlibMod::Time);
                            self.emit(indent, "# lowered natively via mayon-rt: time");
                        }
                        other => {
                            self.record_unmapped_import(other);
                            self.emit(
                                indent,
                                format!(
                                    "# @mayon:unmapped-import {} — requires pyffi or native replacement",
                                    other
                                ),
                            );
                        }
                    }
                }
            }
            Stmt::ImportFrom(imp) => {
                let module = imp.module.as_ref().map(|m| m.as_str()).unwrap_or("");
                match module {
                    "pathlib" => {
                        let mut handled = false;
                        for alias in &imp.names {
                            let orig = alias.name.as_str();
                            let bound = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                            if orig == "Path" {
                                self.symbol_aliases
                                    .insert(bound.to_string(), StdlibSymbol::PathClass);
                                handled = true;
                            } else {
                                self.record_unmapped_import(&format!("pathlib.{}", orig));
                            }
                        }
                        if handled {
                            self.emit(indent, "# lowered natively via mayon-rt: pathlib.Path");
                        }
                    }
                    "os" => {
                        let mut any_mapped = false;
                        for alias in &imp.names {
                            let orig = alias.name.as_str();
                            let bound = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                            match orig {
                                "path" => {
                                    self.module_aliases
                                        .insert(bound.to_string(), StdlibMod::OsPath);
                                    any_mapped = true;
                                }
                                "getenv" => {
                                    self.symbol_aliases
                                        .insert(bound.to_string(), StdlibSymbol::OsGetenv);
                                    any_mapped = true;
                                }
                                "remove" | "unlink" => {
                                    self.symbol_aliases
                                        .insert(bound.to_string(), StdlibSymbol::OsRemove);
                                    any_mapped = true;
                                }
                                other => {
                                    self.record_unmapped_import(&format!("os.{}", other));
                                }
                            }
                        }
                        if any_mapped {
                            self.emit(indent, "# lowered natively via mayon-rt: os");
                        }
                    }
                    "os.path" => {
                        let mut any_mapped = false;
                        for alias in &imp.names {
                            let orig = alias.name.as_str();
                            let bound = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                            if orig == "exists" {
                                self.symbol_aliases
                                    .insert(bound.to_string(), StdlibSymbol::OsPathExists);
                                any_mapped = true;
                            } else {
                                self.record_unmapped_import(&format!("os.path.{}", orig));
                            }
                        }
                        if any_mapped {
                            self.emit(indent, "# lowered natively via mayon-rt: os.path");
                        }
                    }
                    "time" => {
                        let mut any_mapped = false;
                        for alias in &imp.names {
                            let orig = alias.name.as_str();
                            let bound = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                            if orig == "time" || orig == "monotonic" {
                                self.symbol_aliases
                                    .insert(bound.to_string(), StdlibSymbol::TimeNow);
                                any_mapped = true;
                            } else {
                                self.record_unmapped_import(&format!("time.{}", orig));
                            }
                        }
                        if any_mapped {
                            self.emit(indent, "# lowered natively via mayon-rt: time");
                        }
                    }
                    other => {
                        self.record_unmapped_import(other);
                        self.emit(
                            indent,
                            format!(
                                "# @mayon:unmapped-import {} — requires pyffi or native replacement",
                                other
                            ),
                        );
                    }
                }
            }
            Stmt::FunctionDef(f) => {
                self.local_vars.clear();
                self.var_types.clear();
                self.mutated_vars = collect_mutated_vars(&f.body);

                let mut params = Vec::new();
                for arg in f.args.posonlyargs.iter().chain(f.args.args.iter()) {
                    let pname = arg.def.arg.to_string();
                    self.local_vars.insert(pname.clone());
                    let ptype = arg
                        .def
                        .annotation
                        .as_deref()
                        .map(expr_to_vartype)
                        .unwrap_or(VarType::Unknown);
                    self.var_types.insert(pname.clone(), ptype);
                    if let Some(ann) = &arg.def.annotation {
                        params.push(format!("{}: {}", pname, self.render_type_expr(ann)));
                    } else {
                        params.push(pname);
                    }
                }

                let sig = if let Some(ret) = &f.returns {
                    self.static_fns += 1;
                    format!(
                        "def {}({}) -> {}:",
                        f.name,
                        params.join(", "),
                        self.render_type_expr(ret)
                    )
                } else {
                    self.dyn_fns += 1;
                    let header = format!("def {}({}):", f.name, params.join(", "));
                    self.hints.push(format!(
                        "- `{}`: missing return/param type annotations; add types for full static optimization.",
                        header
                    ));
                    self.emit(
                        indent,
                        "# @dyn: add explicit type annotations for static speedup",
                    );
                    header
                };

                self.emit(indent, sig);
                self.transpile_block(&f.body, indent + 1);
            }
            Stmt::ClassDef(c) => {
                self.emit(indent, format!("struct {}:", c.name));
                let mut wrote_field = false;
                for item in &c.body {
                    match item {
                        Stmt::AnnAssign(ann) => {
                            if let Expr::Name(n) = ann.target.as_ref() {
                                self.emit(
                                    indent + 1,
                                    format!(
                                        "{}: {}",
                                        n.id,
                                        self.render_type_expr(&ann.annotation)
                                    ),
                                );
                                wrote_field = true;
                            }
                        }
                        Stmt::Pass(_) => {}
                        other => {
                            self.transpile_stmt(other, indent + 1);
                            wrote_field = true;
                        }
                    }
                }
                if !wrote_field {
                    self.emit(indent + 1, "pass");
                }
            }
            Stmt::If(if_stmt) if indent == 0 && is_main_guard(stmt) => {
                self.local_vars.clear();
                self.var_types.clear();
                self.mutated_vars = collect_mutated_vars(&if_stmt.body);
                self.static_fns += 1;
                self.emit(indent, "def main() -> int:");
                self.transpile_block(&if_stmt.body, indent + 1);
                if !matches!(if_stmt.body.last(), Some(Stmt::Return(_))) {
                    self.emit(indent + 1, "return 0");
                }
            }
            Stmt::If(if_stmt) => {
                let cond = self.render_expr(&if_stmt.test);
                self.emit(indent, format!("if {}:", cond));
                self.transpile_block(&if_stmt.body, indent + 1);
                self.emit_orelse(&if_stmt.orelse, indent);
            }
            Stmt::For(for_stmt) => {
                if let Some((var_name, range_expr)) = self.try_convert_for_range(for_stmt) {
                    self.local_vars.insert(var_name.clone());
                    self.var_types.insert(var_name.clone(), VarType::Int);
                    self.emit(indent, format!("for {} in {}:", var_name, range_expr));
                    self.transpile_block(&for_stmt.body, indent + 1);
                } else {
                    let target = self.render_expr(&for_stmt.target);
                    let iter = self.render_expr(&for_stmt.iter);
                    self.emit(indent, format!("for {} in {}:", target, iter));
                    self.transpile_block(&for_stmt.body, indent + 1);
                }
            }
            Stmt::While(w) => {
                let cond = self.render_expr(&w.test);
                self.emit(indent, format!("while {}:", cond));
                self.transpile_block(&w.body, indent + 1);
            }
            Stmt::Return(r) => {
                if let Some(val) = &r.value {
                    let rendered = self.render_expr(val);
                    self.emit(indent, format!("return {}", rendered));
                } else {
                    self.emit(indent, "return");
                }
            }
            Stmt::Assign(a) => {
                if a.targets.len() == 1 {
                    if let Expr::Name(n) = &a.targets[0] {
                        let name = n.id.to_string();
                        let val_ty = self.infer_expr_type(&a.value);
                        let rhs = self.render_expr(&a.value);
                        if !self.local_vars.contains(&name) {
                            self.local_vars.insert(name.clone());
                            self.var_types.insert(name.clone(), val_ty);
                            if self.mutated_vars.contains(&name) {
                                self.emit(indent, format!("let mut {} = {}", name, rhs));
                            } else {
                                self.emit(indent, format!("let {} = {}", name, rhs));
                            }
                        } else {
                            if val_ty != VarType::Unknown {
                                self.var_types.insert(name, val_ty);
                            }
                            self.emit(indent, format!("{} = {}", n.id, rhs));
                        }
                        return;
                    }
                }
                let lhs = a
                    .targets
                    .iter()
                    .map(|t| self.render_expr(t))
                    .collect::<Vec<_>>()
                    .join(" = ");
                let rhs = self.render_expr(&a.value);
                self.emit(indent, format!("{} = {}", lhs, rhs));
            }
            Stmt::AnnAssign(a) => {
                if let (Expr::Name(n), Some(val)) = (a.target.as_ref(), a.value.as_ref()) {
                    let name = n.id.to_string();
                    let ann_ty = expr_to_vartype(&a.annotation);
                    let rhs = self.render_expr(val);
                    if !self.local_vars.contains(&name) {
                        self.local_vars.insert(name.clone());
                        self.var_types.insert(name.clone(), ann_ty);
                        let mut_kw = if self.mutated_vars.contains(&name) {
                            "mut "
                        } else {
                            ""
                        };
                        self.emit(
                            indent,
                            format!(
                                "let {}{}: {} = {}",
                                mut_kw,
                                name,
                                self.render_type_expr(&a.annotation),
                                rhs
                            ),
                        );
                    } else {
                        self.emit(indent, format!("{} = {}", name, rhs));
                    }
                }
            }
            Stmt::AugAssign(a) => {
                let target = self.render_expr(&a.target);
                let op = render_binop(a.op);
                let rhs = self.render_expr(&a.value);
                self.emit(indent, format!("{} {}= {}", target, op, rhs));
            }
            Stmt::Expr(e) => {
                if let Expr::Constant(c) = e.value.as_ref() {
                    if matches!(c.value, Constant::Str(_)) {
                        // Ignore bare docstrings in function/module bodies
                        return;
                    }
                }
                let rendered = self.render_expr(&e.value);
                self.emit(indent, rendered);
            }
            Stmt::Break(_) => self.emit(indent, "break"),
            Stmt::Continue(_) => self.emit(indent, "continue"),
            Stmt::Pass(_) => self.emit(indent, "pass"),
            other => {
                self.emit(
                    indent,
                    format!("# @mayon:unsupported-stmt {:?}", std::mem::discriminant(other)),
                );
            }
        }
    }

    fn emit_orelse(&mut self, orelse: &[Stmt], indent: usize) {
        if orelse.is_empty() {
            return;
        }
        if orelse.len() == 1 {
            if let Stmt::If(elif_stmt) = &orelse[0] {
                let cond = self.render_expr(&elif_stmt.test);
                self.emit(indent, format!("elif {}:", cond));
                self.transpile_block(&elif_stmt.body, indent + 1);
                self.emit_orelse(&elif_stmt.orelse, indent);
                return;
            }
        }
        self.emit(indent, "else:");
        self.transpile_block(orelse, indent + 1);
    }

    fn transpile_block(&mut self, stmts: &[Stmt], indent: usize) {
        if stmts.is_empty() {
            self.emit(indent, "pass");
            return;
        }
        for s in stmts {
            self.transpile_stmt(s, indent);
        }
    }

    fn try_convert_for_range(&mut self, for_stmt: &ast::StmtFor) -> Option<(String, String)> {
        let Expr::Name(var_name) = for_stmt.target.as_ref() else {
            return None;
        };
        let Expr::Call(call) = for_stmt.iter.as_ref() else {
            return None;
        };
        let Expr::Name(func_name) = call.func.as_ref() else {
            return None;
        };
        if func_name.id.as_str() != "range" {
            return None;
        }
        match call.args.len() {
            1 => Some((
                var_name.id.to_string(),
                format!("0..{}", self.render_expr(&call.args[0])),
            )),
            2 => Some((
                var_name.id.to_string(),
                format!(
                    "{}..{}",
                    self.render_expr(&call.args[0]),
                    self.render_expr(&call.args[1])
                ),
            )),
            _ => None,
        }
    }

    fn render_expr(&mut self, expr: &Expr) -> String {
        match expr {
            Expr::Constant(c) => match &c.value {
                Constant::None => "None".to_string(),
                Constant::Bool(true) => "true".to_string(),
                Constant::Bool(false) => "false".to_string(),
                Constant::Int(i) => i.to_string(),
                Constant::Float(f) => {
                    let s = f.to_string();
                    if s.contains('.') {
                        s
                    } else {
                        format!("{}.0", s)
                    }
                }
                Constant::Str(s) => format!("{:?}", s),
                _ => "0".to_string(),
            },
            Expr::Name(n) => n.id.to_string(),
            Expr::Attribute(attr) => {
                format!("{}.{}", self.render_expr(&attr.value), attr.attr)
            }
            Expr::BinOp(b) => {
                let l = self.render_expr(&b.left);
                let r = self.render_expr(&b.right);
                let op = render_binop(b.op);
                format!("({} {} {})", l, op, r)
            }
            Expr::UnaryOp(u) => {
                let operand = self.render_expr(&u.operand);
                match u.op {
                    UnaryOp::USub => format!("-{}", operand),
                    UnaryOp::UAdd => operand,
                    UnaryOp::Not => format!("not {}", operand),
                    UnaryOp::Invert => format!("~{}", operand),
                }
            }
            Expr::BoolOp(b) => {
                let sep = match b.op {
                    BoolOp::And => " and ",
                    BoolOp::Or => " or ",
                };
                let parts: Vec<String> = b.values.iter().map(|v| self.render_expr(v)).collect();
                format!("({})", parts.join(sep))
            }
            Expr::Compare(cmp) => {
                let mut out = self.render_expr(&cmp.left);
                for (op, right) in cmp.ops.iter().zip(cmp.comparators.iter()) {
                    let op_str = match op {
                        CmpOp::Eq => "==",
                        CmpOp::NotEq => "!=",
                        CmpOp::Lt => "<",
                        CmpOp::LtE => "<=",
                        CmpOp::Gt => ">",
                        CmpOp::GtE => ">=",
                        CmpOp::Is => "==",
                        CmpOp::IsNot => "!=",
                        CmpOp::In => "in",
                        CmpOp::NotIn => "not in",
                    };
                    out.push_str(&format!(" {} {}", op_str, self.render_expr(right)));
                }
                out
            }
            Expr::Call(call) => self.render_call(call),
            Expr::IfExp(if_exp) => format!(
                "if {} then {} else {}",
                self.render_expr(&if_exp.test),
                self.render_expr(&if_exp.body),
                self.render_expr(&if_exp.orelse)
            ),
            Expr::List(list) => {
                let elems: Vec<String> = list.elts.iter().map(|e| self.render_expr(e)).collect();
                format!("[{}]", elems.join(", "))
            }
            Expr::Subscript(sub) => {
                format!(
                    "{}[{}]",
                    self.render_expr(&sub.value),
                    self.render_expr(&sub.slice)
                )
            }
            _ => "0".to_string(),
        }
    }

    fn render_call(&mut self, call: &ExprCall) -> String {
        // 1. Check stdlib lowering first
        if let Some(lowered) = self.try_lower_stdlib_call(call) {
            return lowered;
        }

        // 2. Check int(time.time() * 1000) pattern -> time_now_ms()
        if let Expr::Name(n) = call.func.as_ref() {
            if n.id.as_str() == "int" && call.args.len() == 1 {
                if is_time_ms_mul(&call.args[0], &self.module_aliases, &self.symbol_aliases) {
                    self.lowered_stdlib_calls += 1;
                    return "time_now_ms()".to_string();
                }
            }
            if n.id.as_str() == "len" && call.args.len() == 1 {
                let rendered = self.render_expr(&call.args[0]);
                return format!("{}.len()", rendered);
            }
            if n.id.as_str() == "print" && call.args.len() == 1 {
                let arg = &call.args[0];
                let ty = self.infer_expr_type(arg);
                let rendered = self.render_expr(arg);
                let fn_name = match ty {
                    VarType::Str | VarType::Path => "print_str",
                    VarType::Float => "print_float",
                    VarType::Bool => "print_bool",
                    VarType::Int | VarType::Unknown => "print_int",
                };
                return format!("{}({})", fn_name, rendered);
            }
        }

        if let Expr::Attribute(attr) = call.func.as_ref() {
            if attr.attr.as_str() == "append" && call.args.len() == 1 {
                let recv = self.render_expr(&attr.value);
                let val = self.render_expr(&call.args[0]);
                return format!("{}.push({})", recv, val);
            }
        }

        let func_str = self.render_expr(&call.func);
        let args: Vec<String> = call.args.iter().map(|a| self.render_expr(a)).collect();
        format!("{}({})", func_str, args.join(", "))
    }

    fn try_lower_stdlib_call(&mut self, call: &ExprCall) -> Option<String> {
        match call.func.as_ref() {
            Expr::Name(n) => {
                let sym = self.symbol_aliases.get(n.id.as_str()).copied()?;
                match sym {
                    StdlibSymbol::PathClass if call.args.len() == 1 => {
                        self.lowered_stdlib_calls += 1;
                        Some(self.render_expr(&call.args[0]))
                    }
                    StdlibSymbol::OsPathExists if call.args.len() == 1 => {
                        self.lowered_stdlib_calls += 1;
                        Some(format!("fs_exists({})", self.render_expr(&call.args[0])))
                    }
                    StdlibSymbol::OsRemove if call.args.len() == 1 => {
                        self.lowered_stdlib_calls += 1;
                        Some(format!("fs_remove({})", self.render_expr(&call.args[0])))
                    }
                    StdlibSymbol::OsGetenv if !call.args.is_empty() => {
                        self.lowered_stdlib_calls += 1;
                        Some(format!("env_get({})", self.render_expr(&call.args[0])))
                    }
                    StdlibSymbol::TimeNow if call.args.is_empty() => {
                        self.lowered_stdlib_calls += 1;
                        Some("time_now_ms()".to_string())
                    }
                    _ => None,
                }
            }
            Expr::Attribute(attr) => self.try_lower_attr_call(attr, &call.args),
            _ => None,
        }
    }

    fn try_lower_attr_call(&mut self, attr: &ExprAttribute, args: &[Expr]) -> Option<String> {
        let method = attr.attr.as_str();

        // Check pathlib.Path(p) or Path(p).method(...)
        if let Expr::Call(inner_call) = attr.value.as_ref() {
            if self.is_path_constructor(inner_call) && inner_call.args.len() == 1 {
                let path_arg = self.render_expr(&inner_call.args[0]);
                return self.lower_path_method(&path_arg, method, args);
            }
        }

        // Check p.method(...) where p has type VarType::Path
        if let Expr::Name(var) = attr.value.as_ref() {
            if self.var_types.get(var.id.as_str()) == Some(&VarType::Path) {
                let path_arg = var.id.to_string();
                return self.lower_path_method(&path_arg, method, args);
            }
        }

        // Check module-qualified calls: os.path.exists(p), os.getenv(k), os.environ.get(k), time.time(), pathlib.Path(p)
        if let Expr::Attribute(inner_attr) = attr.value.as_ref() {
            if let Expr::Name(mod_var) = inner_attr.value.as_ref() {
                if self.module_aliases.get(mod_var.id.as_str()) == Some(&StdlibMod::Os) {
                    if inner_attr.attr.as_str() == "path" && method == "exists" && args.len() == 1
                    {
                        self.lowered_stdlib_calls += 1;
                        return Some(format!("fs_exists({})", self.render_expr(&args[0])));
                    }
                    if inner_attr.attr.as_str() == "environ"
                        && method == "get"
                        && !args.is_empty()
                    {
                        self.lowered_stdlib_calls += 1;
                        return Some(format!("env_get({})", self.render_expr(&args[0])));
                    }
                }
            }
        }

        if let Expr::Name(mod_var) = attr.value.as_ref() {
            if let Some(m) = self.module_aliases.get(mod_var.id.as_str()).copied() {
                match (m, method) {
                    (StdlibMod::OsPath, "exists") if args.len() == 1 => {
                        self.lowered_stdlib_calls += 1;
                        return Some(format!("fs_exists({})", self.render_expr(&args[0])));
                    }
                    (StdlibMod::Os, "remove" | "unlink") if args.len() == 1 => {
                        self.lowered_stdlib_calls += 1;
                        return Some(format!("fs_remove({})", self.render_expr(&args[0])));
                    }
                    (StdlibMod::Os, "getenv") if !args.is_empty() => {
                        self.lowered_stdlib_calls += 1;
                        return Some(format!("env_get({})", self.render_expr(&args[0])));
                    }
                    (StdlibMod::Pathlib, "Path") if args.len() == 1 => {
                        self.lowered_stdlib_calls += 1;
                        return Some(self.render_expr(&args[0]));
                    }
                    (StdlibMod::Time, "time" | "monotonic") if args.is_empty() => {
                        self.lowered_stdlib_calls += 1;
                        return Some("time_now_ms()".to_string());
                    }
                    _ => {}
                }
            }
        }

        None
    }

    fn lower_path_method(
        &mut self,
        path_arg: &str,
        method: &str,
        args: &[Expr],
    ) -> Option<String> {
        match method {
            "exists" if args.is_empty() => {
                self.lowered_stdlib_calls += 1;
                Some(format!("fs_exists({})", path_arg))
            }
            "read_text" if args.is_empty() => {
                self.lowered_stdlib_calls += 1;
                Some(format!("fs_read({})", path_arg))
            }
            "write_text" if args.len() == 1 => {
                self.lowered_stdlib_calls += 1;
                Some(format!("fs_write({}, {})", path_arg, self.render_expr(&args[0])))
            }
            "unlink" if args.is_empty() => {
                self.lowered_stdlib_calls += 1;
                Some(format!("fs_remove({})", path_arg))
            }
            _ => None,
        }
    }

    fn is_path_constructor(&self, call: &ExprCall) -> bool {
        match call.func.as_ref() {
            Expr::Name(n) => {
                self.symbol_aliases.get(n.id.as_str()) == Some(&StdlibSymbol::PathClass)
            }
            Expr::Attribute(attr) => {
                if let Expr::Name(m) = attr.value.as_ref() {
                    self.module_aliases.get(m.id.as_str()) == Some(&StdlibMod::Pathlib)
                        && attr.attr.as_str() == "Path"
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn infer_expr_type(&self, expr: &Expr) -> VarType {
        match expr {
            Expr::Constant(c) => match c.value {
                Constant::Int(_) => VarType::Int,
                Constant::Float(_) => VarType::Float,
                Constant::Str(_) => VarType::Str,
                Constant::Bool(_) => VarType::Bool,
                _ => VarType::Unknown,
            },
            Expr::Name(n) => self
                .var_types
                .get(n.id.as_str())
                .copied()
                .unwrap_or(VarType::Unknown),
            Expr::Call(call) => {
                if self.is_path_constructor(call) {
                    return VarType::Path;
                }
                if let Expr::Attribute(attr) = call.func.as_ref() {
                    match attr.attr.as_str() {
                        "read_text" | "getenv" | "get" => return VarType::Str,
                        "exists" | "write_text" | "unlink" | "remove" => return VarType::Bool,
                        "time" | "monotonic" => return VarType::Int,
                        _ => {}
                    }
                }
                if let Expr::Name(n) = call.func.as_ref() {
                    if n.id.as_str() == "len" {
                        return VarType::Int;
                    }
                    if let Some(sym) = self.symbol_aliases.get(n.id.as_str()) {
                        return match sym {
                            StdlibSymbol::PathClass => VarType::Path,
                            StdlibSymbol::OsGetenv => VarType::Str,
                            StdlibSymbol::OsPathExists | StdlibSymbol::OsRemove => VarType::Bool,
                            StdlibSymbol::TimeNow => VarType::Int,
                        };
                    }
                    if let Some(ty) = self.fn_return_types.get(n.id.as_str()) {
                        return *ty;
                    }
                }
                VarType::Unknown
            }
            Expr::BinOp(b) => {
                let l = self.infer_expr_type(&b.left);
                let r = self.infer_expr_type(&b.right);
                if l == VarType::Float || r == VarType::Float {
                    VarType::Float
                } else if l == VarType::Str || r == VarType::Str {
                    VarType::Str
                } else if l == VarType::Int && r == VarType::Int {
                    VarType::Int
                } else {
                    VarType::Unknown
                }
            }
            Expr::Compare(_) | Expr::BoolOp(_) => VarType::Bool,
            _ => VarType::Unknown,
        }
    }

    fn render_type_expr(&self, expr: &Expr) -> String {
        match expr {
            Expr::Name(n) => match n.id.as_str() {
                "Path" => "str".to_string(),
                other => other.to_string(),
            },
            Expr::Subscript(s) => format!(
                "{}[{}]",
                self.render_type_expr(&s.value),
                self.render_type_expr(&s.slice)
            ),
            _ => "int".to_string(),
        }
    }

    fn record_unmapped_import(&mut self, name: &str) {
        if !self.unmapped_imports.iter().any(|x| x == name) {
            self.unmapped_imports.push(name.to_string());
        }
    }
}

fn is_main_guard(stmt: &Stmt) -> bool {
    let Stmt::If(if_stmt) = stmt else {
        return false;
    };
    let Expr::Compare(cmp) = if_stmt.test.as_ref() else {
        return false;
    };
    let Expr::Name(lhs) = cmp.left.as_ref() else {
        return false;
    };
    if lhs.id.as_str() != "__name__" || cmp.ops.len() != 1 || cmp.comparators.len() != 1 {
        return false;
    }
    if !matches!(cmp.ops[0], CmpOp::Eq) {
        return false;
    }
    matches!(
        &cmp.comparators[0],
        Expr::Constant(c) if matches!(&c.value, Constant::Str(s) if s == "__main__")
    )
}

fn is_time_ms_mul(
    expr: &Expr,
    module_aliases: &HashMap<String, StdlibMod>,
    symbol_aliases: &HashMap<String, StdlibSymbol>,
) -> bool {
    let Expr::BinOp(b) = expr else {
        return false;
    };
    if !matches!(b.op, Operator::Mult) {
        return false;
    }
    let is_thousand = |e: &Expr| {
        matches!(
            e,
            Expr::Constant(c) if matches!(c.value, Constant::Int(ref i) if i.to_string() == "1000")
        )
    };
    let is_time_call = |e: &Expr| -> bool {
        let Expr::Call(c) = e else {
            return false;
        };
        if !c.args.is_empty() {
            return false;
        }
        match c.func.as_ref() {
            Expr::Name(n) => symbol_aliases.get(n.id.as_str()) == Some(&StdlibSymbol::TimeNow),
            Expr::Attribute(a) => {
                if let Expr::Name(m) = a.value.as_ref() {
                    module_aliases.get(m.id.as_str()) == Some(&StdlibMod::Time)
                        && matches!(a.attr.as_str(), "time" | "monotonic")
                } else {
                    false
                }
            }
            _ => false,
        }
    };
    (is_time_call(&b.left) && is_thousand(&b.right))
        || (is_time_call(&b.right) && is_thousand(&b.left))
}

fn expr_to_vartype(expr: &Expr) -> VarType {
    match expr {
        Expr::Name(n) => match n.id.as_str() {
            "int" => VarType::Int,
            "float" => VarType::Float,
            "str" => VarType::Str,
            "bool" => VarType::Bool,
            "Path" => VarType::Path,
            _ => VarType::Unknown,
        },
        _ => VarType::Unknown,
    }
}

fn render_binop(op: Operator) -> &'static str {
    match op {
        Operator::Add => "+",
        Operator::Sub => "-",
        Operator::Mult => "*",
        Operator::Div | Operator::FloorDiv => "/",
        Operator::Mod => "%",
        Operator::Pow => "**",
        Operator::LShift => "<<",
        Operator::RShift => ">>",
        Operator::BitOr => "|",
        Operator::BitXor => "^",
        Operator::BitAnd => "&",
        Operator::MatMult => "@",
    }
}

fn collect_mutated_vars(stmts: &[Stmt]) -> HashSet<String> {
    let mut assign_counts: HashMap<String, usize> = HashMap::new();
    let mut aug_mutated: HashSet<String> = HashSet::new();
    scan_stmts_for_mutations(stmts, &mut assign_counts, &mut aug_mutated);

    let mut mutated = aug_mutated;
    for (name, count) in assign_counts {
        if count > 1 {
            mutated.insert(name);
        }
    }
    mutated
}

fn scan_stmts_for_mutations(
    stmts: &[Stmt],
    assign_counts: &mut HashMap<String, usize>,
    aug_mutated: &mut HashSet<String>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Assign(a) => {
                for t in &a.targets {
                    if let Expr::Name(n) = t {
                        *assign_counts.entry(n.id.to_string()).or_insert(0) += 1;
                    }
                }
            }
            Stmt::AnnAssign(a) => {
                if let Expr::Name(n) = a.target.as_ref() {
                    if a.value.is_some() {
                        *assign_counts.entry(n.id.to_string()).or_insert(0) += 1;
                    }
                }
            }
            Stmt::AugAssign(a) => {
                if let Expr::Name(n) = a.target.as_ref() {
                    aug_mutated.insert(n.id.to_string());
                }
            }
            Stmt::If(i) => {
                scan_stmts_for_mutations(&i.body, assign_counts, aug_mutated);
                scan_stmts_for_mutations(&i.orelse, assign_counts, aug_mutated);
            }
            Stmt::For(f) => {
                scan_stmts_for_mutations(&f.body, assign_counts, aug_mutated);
                scan_stmts_for_mutations(&f.orelse, assign_counts, aug_mutated);
            }
            Stmt::While(w) => {
                scan_stmts_for_mutations(&w.body, assign_counts, aug_mutated);
                scan_stmts_for_mutations(&w.orelse, assign_counts, aug_mutated);
            }
            _ => {}
        }
    }
}

/// Transpiles Python source code into Mayon (`.myn`) and generates a migration report.
pub fn migrate_python(py_src: &str) -> MigrationResult {
    let mut transpiler = Transpiler::new();

    match parse(py_src, Mode::Module, "<input>") {
        Ok(Mod::Module(module)) => {
            transpiler.transpile_module(&module.body);
        }
        Ok(_) => {
            transpiler.emit(0, "# @mayon:error unexpected non-module Python AST");
        }
        Err(err) => {
            transpiler.emit(0, format!("# @mayon:parse-error {}", err));
        }
    }

    let mayon_code = if transpiler.out_lines.is_empty() {
        String::new()
    } else {
        transpiler.out_lines.join("\n") + "\n"
    };

    let total = transpiler.static_fns + transpiler.dyn_fns;
    let pct = (transpiler.static_fns * 100)
        .checked_div(total)
        .unwrap_or(100);

    let mut report_md = String::new();
    report_md.push_str("# Mayon Migration Report\n\n");
    report_md.push_str(&format!("- **Static functions:** {}\n", transpiler.static_fns));
    report_md.push_str(&format!(
        "- **Dynamic/untyped functions (`@dyn`):** {}\n",
        transpiler.dyn_fns
    ));
    report_md.push_str(&format!("- **Static conversion rate:** {}%\n", pct));
    report_md.push_str(&format!(
        "- **Natively lowered stdlib calls (`mayon-rt`):** {}\n",
        transpiler.lowered_stdlib_calls
    ));

    if !transpiler.unmapped_imports.is_empty() {
        report_md.push_str("\n## Unmapped Imports (Requires `pyffi` or Native Replacement)\n");
        for imp in &transpiler.unmapped_imports {
            report_md.push_str(&format!("- `{}`\n", imp));
        }
    }

    if !transpiler.hints.is_empty() {
        report_md.push_str("\n## Optimization Hints\n");
        for h in &transpiler.hints {
            report_md.push_str(h);
            report_md.push('\n');
        }
    }

    MigrationResult {
        mayon_code,
        report_md,
        static_fns: transpiler.static_fns,
        dyn_fns: transpiler.dyn_fns,
        lowered_stdlib_calls: transpiler.lowered_stdlib_calls,
        unmapped_imports: transpiler.unmapped_imports,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_migrate_fib_py() {
        let py = "\
def fib(n: int) -> int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

if __name__ == \"__main__\":
    res = fib(30)
    print(res)
";
        let res = migrate_python(py);
        assert_eq!(res.static_fns, 2);
        assert_eq!(res.dyn_fns, 0);
        assert!(res.mayon_code.contains("def main() -> int:"));
        assert!(res.mayon_code.contains("let res = fib(30)"));
        assert!(res.mayon_code.contains("print_int(res)"));
        assert!(res.mayon_code.contains("return 0"));
    }

    #[test]
    fn test_migrate_os_pathlib_time_and_mut() {
        let py = "\
import os
from pathlib import Path
import time

def sum_squares(n: int) -> int:
    acc = 0
    for i in range(n):
        acc += i * i
    return acc

if __name__ == \"__main__\":
    t0 = int(time.time() * 1000)
    total = sum_squares(100)
    p = Path(\"out.txt\")
    p.write_text(\"ok\")
    if os.path.exists(\"out.txt\"):
        txt = p.read_text()
        print(txt)
    env_os = os.getenv(\"OS\")
    print(env_os)
    p.unlink()
    elapsed = int(time.time() * 1000) - t0
    print(total)
    print(elapsed)
";
        let res = migrate_python(py);
        assert_eq!(res.static_fns, 2);
        assert_eq!(res.dyn_fns, 0);
        assert!(res.lowered_stdlib_calls >= 7);
        assert!(res.unmapped_imports.is_empty());
        assert!(res.mayon_code.contains("let mut acc = 0"));
        assert!(res.mayon_code.contains("for i in 0..n:"));
        assert!(res.mayon_code.contains("let t0 = time_now_ms()"));
        assert!(res.mayon_code.contains("fs_write(p, \"ok\")"));
        assert!(res.mayon_code.contains("if fs_exists(\"out.txt\"):"));
        assert!(res.mayon_code.contains("let txt = fs_read(p)"));
        assert!(res.mayon_code.contains("print_str(txt)"));
        assert!(res.mayon_code.contains("let env_os = env_get(\"OS\")"));
        assert!(res.mayon_code.contains("print_str(env_os)"));
        assert!(res.mayon_code.contains("fs_remove(p)"));
        assert!(res.mayon_code.contains("print_int(total)"));
    }

    #[test]
    fn test_migrate_unmapped_third_party_import() {
        let py = "\
import requests
from numpy import array

def fetch(x):
    return x
";
        let res = migrate_python(py);
        assert_eq!(res.static_fns, 0);
        assert_eq!(res.dyn_fns, 1);
        assert_eq!(res.unmapped_imports, vec!["requests", "numpy"]);
        assert!(res.mayon_code.contains("@mayon:unmapped-import requests"));
        assert!(res.mayon_code.contains("@mayon:unmapped-import numpy"));
        assert!(res.report_md.contains("## Unmapped Imports"));
    }

    #[test]
    fn test_migrate_list_append_and_len() {
        let py = "\
def total_items(n: int) -> int:
    xs: list[int] = []
    for i in range(n):
        xs.append(i)
    return len(xs)
";
        let res = migrate_python(py);
        assert_eq!(res.static_fns, 1);
        assert!(res.mayon_code.contains("xs.push(i)"));
        assert!(res.mayon_code.contains("return xs.len()"));
    }
}
