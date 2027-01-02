//! CFG-based Mid-level IR (MIR) lowering, explicit Drop insertion,
//! and fixed-point forward dataflow move/borrow analysis.

use std::collections::{HashMap, HashSet};

use mayon_lexer::Span;
use mayon_parser::{BinOp, Ownership};
use mayon_typeck::{
    Ty, TypedExpr, TypedExprKind, TypedFn, TypedPattern, TypedProgram, TypedStmt,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub usize);

#[derive(Debug, Clone)]
pub struct MirProgram {
    pub functions: Vec<MirFn>,
}

#[derive(Debug, Clone)]
pub struct MirLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: Ty,
    pub is_param: bool,
}

#[derive(Debug, Clone)]
pub struct MirFn {
    pub name: String,
    pub params: Vec<(LocalId, Ownership, Ty)>,
    pub locals: Vec<MirLocal>,
    pub blocks: Vec<BasicBlock>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct BasicBlock {
    pub id: BlockId,
    pub stmts: Vec<MirStmt>,
    pub terminator: Terminator,
}

#[derive(Debug, Clone)]
pub enum MirOperand {
    Copy(LocalId, Span),
    Move(LocalId, Span),
    Borrow(LocalId, Ownership, Span),
    Const,
}

#[derive(Debug, Clone)]
pub enum MirRvalue {
    Use(MirOperand),
    ListLit(Vec<MirOperand>),
    DictLit(Vec<(MirOperand, MirOperand)>),
    StructInit(Vec<MirOperand>),
    Index {
        target: MirOperand,
        index: MirOperand,
    },
    FieldAccess {
        target: MirOperand,
    },
    Unary(MirOperand),
    Binary {
        op: BinOp,
        lhs: MirOperand,
        rhs: MirOperand,
    },
    MethodCall {
        target: MirOperand,
        method: String,
        args: Vec<MirOperand>,
    },
    Call {
        callee: String,
        args: Vec<MirOperand>,
    },
}

#[derive(Debug, Clone)]
pub enum MirStmt {
    Assign {
        local: LocalId,
        rvalue: MirRvalue,
        span: Span,
    },
    FieldAssign {
        target: MirOperand,
        value: MirOperand,
        span: Span,
    },
    IndexAssign {
        target: MirOperand,
        index: MirOperand,
        value: MirOperand,
        span: Span,
    },
    Call {
        callee: String,
        args: Vec<MirOperand>,
        span: Span,
    },
    Eval(MirRvalue, Span),
    Drop {
        local: LocalId,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub enum Terminator {
    Goto(BlockId),
    Branch {
        cond: MirOperand,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Return(Option<MirOperand>),
    Unreachable,
}

fn is_copy(ty: &Ty) -> bool {
    matches!(ty, Ty::I64 | Ty::F64 | Ty::Bool | Ty::Void)
}

fn is_heap_ty(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::List(_) | Ty::Dict(_, _) | Ty::Struct(_) | Ty::Enum(_) | Ty::Option(_) | Ty::Result(_, _)
    )
}

/// Lowers a typed program into a CFG-based [`MirProgram`] with explicit `Drop`s.
pub fn lower_to_mir(prog: &TypedProgram) -> MirProgram {
    let mut fn_params: HashMap<String, Vec<Ownership>> = HashMap::new();
    for f in &prog.functions {
        fn_params.insert(
            f.name.clone(),
            f.params.iter().map(|(_, own, _)| *own).collect(),
        );
    }
    for ext in &prog.externals {
        fn_params.insert(
            ext.name.clone(),
            ext.params.iter().map(|(_, own, _)| *own).collect(),
        );
    }

    let functions = prog
        .functions
        .iter()
        .map(|f| lower_fn(f, &fn_params))
        .collect();
    MirProgram { functions }
}

struct MirBuilder<'a> {
    fn_params: &'a HashMap<String, Vec<Ownership>>,
    locals: Vec<MirLocal>,
    name_to_local: HashMap<String, LocalId>,
    blocks: Vec<BasicBlock>,
    cur_bb: BlockId,
    scopes: Vec<Vec<LocalId>>,
    loop_stack: Vec<(Option<String>, BlockId, BlockId, usize)>,
}

impl<'a> MirBuilder<'a> {
    fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.blocks.len());
        self.blocks.push(BasicBlock {
            id,
            stmts: Vec::new(),
            terminator: Terminator::Unreachable,
        });
        id
    }

    fn alloc_local(&mut self, name: String, ty: Ty, is_param: bool) -> LocalId {
        let id = LocalId(self.locals.len());
        self.locals.push(MirLocal {
            id,
            name: name.clone(),
            ty,
            is_param,
        });
        self.name_to_local.insert(name, id);
        id
    }

    fn emit(&mut self, stmt: MirStmt) {
        self.blocks[self.cur_bb.0].stmts.push(stmt);
    }

    fn terminate(&mut self, term: Terminator) {
        self.blocks[self.cur_bb.0].terminator = term;
    }

    fn emit_scope_drops(&mut self, depth: usize, span: Span) {
        if self.scopes.len() <= depth {
            return;
        }
        let to_drop: Vec<LocalId> = self.scopes[depth..]
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev().copied())
            .collect();
        for local in to_drop {
            self.emit(MirStmt::Drop { local, span });
        }
    }

    fn pop_scope_with_drops(&mut self, span: Span) {
        if let Some(scope) = self.scopes.pop() {
            for local in scope.into_iter().rev() {
                self.emit(MirStmt::Drop { local, span });
            }
        }
    }

    fn lower_operand(&mut self, expr: &TypedExpr, usage: Ownership) -> MirOperand {
        match &expr.kind {
            TypedExprKind::Var(name) => {
                if let Some(&lid) = self.name_to_local.get(name) {
                    let ty = &self.locals[lid.0].ty;
                    match usage {
                        Ownership::Own | Ownership::Default => {
                            if is_copy(ty) {
                                MirOperand::Copy(lid, expr.span)
                            } else {
                                MirOperand::Move(lid, expr.span)
                            }
                        }
                        Ownership::Ref | Ownership::MutRef => {
                            MirOperand::Borrow(lid, usage, expr.span)
                        }
                    }
                } else {
                    MirOperand::Const
                }
            }
            _ => {
                let rv = self.lower_rvalue(expr);
                self.emit(MirStmt::Eval(rv, expr.span));
                MirOperand::Const
            }
        }
    }

    fn lower_rvalue(&mut self, expr: &TypedExpr) -> MirRvalue {
        match &expr.kind {
            TypedExprKind::Int(_)
            | TypedExprKind::Float(_)
            | TypedExprKind::Bool(_)
            | TypedExprKind::Str(_)
            | TypedExprKind::FuncAddr(_) => MirRvalue::Use(MirOperand::Const),
            TypedExprKind::Var(_) => {
                let op = self.lower_operand(expr, Ownership::Own);
                MirRvalue::Use(op)
            }
            TypedExprKind::ListLit(elems) => {
                let ops = elems
                    .iter()
                    .map(|e| self.lower_operand(e, Ownership::Own))
                    .collect();
                MirRvalue::ListLit(ops)
            }
            TypedExprKind::DictLit(entries) => {
                let ops = entries
                    .iter()
                    .map(|(k, v)| {
                        (
                            self.lower_operand(k, Ownership::Own),
                            self.lower_operand(v, Ownership::Own),
                        )
                    })
                    .collect();
                MirRvalue::DictLit(ops)
            }
            TypedExprKind::StructInit { args, .. } | TypedExprKind::EnumInit { args, .. } => {
                let ops = args
                    .iter()
                    .map(|a| self.lower_operand(a, Ownership::Own))
                    .collect();
                MirRvalue::StructInit(ops)
            }
            TypedExprKind::Try { expr: inner } | TypedExprKind::Await(inner) => {
                let op = self.lower_operand(inner, Ownership::Ref);
                MirRvalue::Use(op)
            }
            TypedExprKind::AsyncCall { callee, args } => {
                let ops = args
                    .iter()
                    .map(|a| self.lower_operand(a, Ownership::Own))
                    .collect();
                MirRvalue::Call {
                    callee: callee.clone(),
                    args: ops,
                }
            }
            TypedExprKind::Index { target, index, .. } => {
                let t = self.lower_operand(target, Ownership::Ref);
                let i = self.lower_operand(index, Ownership::Ref);
                MirRvalue::Index {
                    target: t,
                    index: i,
                }
            }
            TypedExprKind::FieldAccess { target, .. } => {
                let t = self.lower_operand(target, Ownership::Ref);
                MirRvalue::FieldAccess { target: t }
            }
            TypedExprKind::Unary { expr: inner, .. } => {
                let op = self.lower_operand(inner, Ownership::Ref);
                MirRvalue::Unary(op)
            }
            TypedExprKind::Binary { op, lhs, rhs } => {
                let l = self.lower_operand(lhs, Ownership::Ref);
                let r = self.lower_operand(rhs, Ownership::Ref);
                MirRvalue::Binary {
                    op: *op,
                    lhs: l,
                    rhs: r,
                }
            }
            TypedExprKind::MethodCall {
                target,
                method,
                args,
            } => {
                let t_own = if method == "push" || method == "set" {
                    Ownership::MutRef
                } else {
                    Ownership::Ref
                };
                let t = self.lower_operand(target, t_own);
                let a = args
                    .iter()
                    .map(|arg| self.lower_operand(arg, Ownership::Own))
                    .collect();
                MirRvalue::MethodCall {
                    target: t,
                    method: method.clone(),
                    args: a,
                }
            }
            TypedExprKind::Call { callee, args } => {
                let param_owns = self.fn_params.get(callee).cloned();
                let mut ops = Vec::with_capacity(args.len());
                for (idx, arg) in args.iter().enumerate() {
                    let own = param_owns
                        .as_ref()
                        .and_then(|v| v.get(idx).copied())
                        .unwrap_or(Ownership::Own);
                    let eff = match own {
                        Ownership::Default => Ownership::Own,
                        other => other,
                    };
                    ops.push(self.lower_operand(arg, eff));
                }
                MirRvalue::Call {
                    callee: callee.clone(),
                    args: ops,
                }
            }
        }
    }

    fn lower_stmts(&mut self, stmts: &[TypedStmt]) -> bool {
        for s in stmts {
            if self.lower_stmt(s) {
                return true;
            }
        }
        false
    }

    fn lower_stmt(&mut self, stmt: &TypedStmt) -> bool {
        match stmt {
            TypedStmt::Let {
                name,
                ty,
                value,
                span,
            } => {
                let rv = self.lower_rvalue(value);
                let lid = if let Some(&existing) = self.name_to_local.get(name) {
                    existing
                } else {
                    let id = self.alloc_local(name.clone(), ty.clone(), false);
                    if is_heap_ty(ty) {
                        if let Some(scope) = self.scopes.last_mut() {
                            scope.push(id);
                        }
                    }
                    id
                };
                self.emit(MirStmt::Assign {
                    local: lid,
                    rvalue: rv,
                    span: *span,
                });
                false
            }
            TypedStmt::Assign {
                target,
                value,
                span,
            } => {
                let rv = self.lower_rvalue(value);
                if let Some(&lid) = self.name_to_local.get(target) {
                    self.emit(MirStmt::Assign {
                        local: lid,
                        rvalue: rv,
                        span: *span,
                    });
                }
                false
            }
            TypedStmt::FieldAssign {
                target,
                value,
                span,
                ..
            } => {
                let t = self.lower_operand(target, Ownership::MutRef);
                let v = self.lower_operand(value, Ownership::Own);
                self.emit(MirStmt::FieldAssign {
                    target: t,
                    value: v,
                    span: *span,
                });
                false
            }
            TypedStmt::IndexAssign {
                target,
                index,
                value,
                span,
                ..
            } => {
                let t = self.lower_operand(target, Ownership::MutRef);
                let i = self.lower_operand(index, Ownership::Ref);
                let v = self.lower_operand(value, Ownership::Own);
                self.emit(MirStmt::IndexAssign {
                    target: t,
                    index: i,
                    value: v,
                    span: *span,
                });
                false
            }
            TypedStmt::Return { value, span } => {
                let op = value
                    .as_ref()
                    .map(|e| self.lower_operand(e, Ownership::Own));
                self.emit_scope_drops(0, *span);
                self.terminate(Terminator::Return(op));
                true
            }
            TypedStmt::Break(label, span) => {
                let target = if let Some(lbl) = label {
                    self.loop_stack
                        .iter()
                        .rfind(|(l, _, _, _)| l.as_deref() == Some(lbl.as_str()))
                        .cloned()
                } else {
                    self.loop_stack.last().cloned()
                };
                if let Some((_, _, exit_bb, depth)) = target {
                    self.emit_scope_drops(depth, *span);
                    self.terminate(Terminator::Goto(exit_bb));
                }
                true
            }
            TypedStmt::Continue(label, span) => {
                let target = if let Some(lbl) = label {
                    self.loop_stack
                        .iter()
                        .rfind(|(l, _, _, _)| l.as_deref() == Some(lbl.as_str()))
                        .cloned()
                } else {
                    self.loop_stack.last().cloned()
                };
                if let Some((_, header_bb, _, depth)) = target {
                    self.emit_scope_drops(depth, *span);
                    self.terminate(Terminator::Goto(header_bb));
                }
                true
            }
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                span,
            } => {
                let c = self.lower_operand(cond, Ownership::Ref);
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: c,
                    then_bb,
                    else_bb,
                });

                self.cur_bb = then_bb;
                self.scopes.push(Vec::new());
                let then_term = self.lower_stmts(then_body);
                if !then_term {
                    self.pop_scope_with_drops(*span);
                    self.terminate(Terminator::Goto(merge_bb));
                } else {
                    self.scopes.pop();
                }

                self.cur_bb = else_bb;
                self.scopes.push(Vec::new());
                let else_term = self.lower_stmts(else_body);
                if !else_term {
                    self.pop_scope_with_drops(*span);
                    self.terminate(Terminator::Goto(merge_bb));
                } else {
                    self.scopes.pop();
                }

                self.cur_bb = merge_bb;
                then_term && else_term
            }
            TypedStmt::While {
                label,
                cond,
                body,
                span,
            } => {
                let header_bb = self.new_block();
                let body_bb = self.new_block();
                let exit_bb = self.new_block();
                self.terminate(Terminator::Goto(header_bb));

                self.cur_bb = header_bb;
                let c = self.lower_operand(cond, Ownership::Ref);
                self.terminate(Terminator::Branch {
                    cond: c,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });

                self.cur_bb = body_bb;
                self.loop_stack
                    .push((label.clone(), header_bb, exit_bb, self.scopes.len()));
                self.scopes.push(Vec::new());
                let body_term = self.lower_stmts(body);
                if !body_term {
                    self.pop_scope_with_drops(*span);
                    self.terminate(Terminator::Goto(header_bb));
                } else {
                    self.scopes.pop();
                }
                self.loop_stack.pop();

                self.cur_bb = exit_bb;
                false
            }
            TypedStmt::Match {
                scrutinee,
                arms,
                span,
            } => {
                let s_op = self.lower_operand(scrutinee, Ownership::Ref);
                self.emit(MirStmt::Eval(MirRvalue::Use(s_op), *span));
                let merge_bb = self.new_block();
                let mut all_term = true;
                for arm in arms {
                    let arm_bb = self.new_block();
                    let next_bb = self.new_block();
                    self.terminate(Terminator::Branch {
                        cond: MirOperand::Const,
                        then_bb: arm_bb,
                        else_bb: next_bb,
                    });
                    self.cur_bb = arm_bb;
                    self.scopes.push(Vec::new());
                    if let TypedPattern::Variant { bindings, .. } = &arm.pattern {
                        for (bname, bty) in bindings {
                            if bname != "_" {
                                let lid = self.alloc_local(bname.clone(), bty.clone(), false);
                                self.scopes.last_mut().unwrap().push(lid);
                            }
                        }
                    }
                    let arm_term = self.lower_stmts(&arm.body);
                    if !arm_term {
                        all_term = false;
                        self.pop_scope_with_drops(arm.span);
                        self.terminate(Terminator::Goto(merge_bb));
                    } else {
                        self.scopes.pop();
                    }
                    self.cur_bb = next_bb;
                }
                self.terminate(Terminator::Goto(merge_bb));
                self.cur_bb = merge_bb;
                all_term
            }
            TypedStmt::ExprStmt { expr, span } => {
                if let TypedExprKind::Call { callee, .. } = &expr.kind {
                    if let MirRvalue::Call { args, .. } = self.lower_rvalue(expr) {
                        self.emit(MirStmt::Call {
                            callee: callee.clone(),
                            args,
                            span: *span,
                        });
                    }
                } else {
                    let rv = self.lower_rvalue(expr);
                    self.emit(MirStmt::Eval(rv, *span));
                }
                false
            }
        }
    }
}

fn lower_fn(f: &TypedFn, fn_params: &HashMap<String, Vec<Ownership>>) -> MirFn {
    let mut b = MirBuilder {
        fn_params,
        locals: Vec::new(),
        name_to_local: HashMap::new(),
        blocks: Vec::new(),
        cur_bb: BlockId(0),
        scopes: vec![Vec::new()],
        loop_stack: Vec::new(),
    };
    let entry = b.new_block();
    b.cur_bb = entry;

    let mut params = Vec::with_capacity(f.params.len());
    for (pname, pown, pty) in &f.params {
        let lid = b.alloc_local(pname.clone(), pty.clone(), true);
        params.push((lid, *pown, pty.clone()));
    }

    let terminated = b.lower_stmts(&f.body);
    if !terminated {
        b.pop_scope_with_drops(f.span);
        b.terminate(Terminator::Return(None));
    } else {
        b.scopes.pop();
    }

    MirFn {
        name: f.name.clone(),
        params,
        locals: b.locals,
        blocks: b.blocks,
        span: f.span,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarState {
    Owned,
    Moved,
}

/// Runs fixed-point forward dataflow move and per-call aliasing checks on [`MirProgram`].
/// Returns `(warning_messages, spans)` on success or `(error_message, span)` on error.
pub fn check_mir_borrows(
    mir: &MirProgram,
    strict: bool,
) -> Result<Vec<(String, Span)>, (String, Span)> {
    let mut warnings = Vec::new();
    for f in &mir.functions {
        check_mir_fn(f, strict, &mut warnings)?;
    }
    Ok(warnings)
}

fn check_mir_fn(
    f: &MirFn,
    strict: bool,
    warnings: &mut Vec<(String, Span)>,
) -> Result<(), (String, Span)> {
    let n = f.blocks.len();
    if n == 0 {
        return Ok(());
    }

    let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); n];
    for bb in &f.blocks {
        match bb.terminator {
            Terminator::Goto(t) => preds[t.0].push(bb.id),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                preds[then_bb.0].push(bb.id);
                preds[else_bb.0].push(bb.id);
            }
            Terminator::Return(_) | Terminator::Unreachable => {}
        }
    }

    let mut reachable = vec![false; n];
    let mut stack = vec![BlockId(0)];
    while let Some(bb) = stack.pop() {
        if reachable[bb.0] {
            continue;
        }
        reachable[bb.0] = true;
        match f.blocks[bb.0].terminator {
            Terminator::Goto(t) => stack.push(t),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                stack.push(then_bb);
                stack.push(else_bb);
            }
            Terminator::Return(_) | Terminator::Unreachable => {}
        }
    }

    let mut init_state: HashMap<LocalId, VarState> = HashMap::new();
    for (lid, _, _) in &f.params {
        init_state.insert(*lid, VarState::Owned);
    }

    let mut in_states: Vec<HashMap<LocalId, VarState>> = vec![HashMap::new(); n];
    let mut out_states: Vec<HashMap<LocalId, VarState>> = vec![HashMap::new(); n];

    let mut changed = true;
    while changed {
        changed = false;
        for bb_idx in 0..n {
            if !reachable[bb_idx] {
                continue;
            }
            let mut joined = if bb_idx == 0 {
                init_state.clone()
            } else {
                HashMap::new()
            };
            for &p in &preds[bb_idx] {
                if !reachable[p.0] {
                    continue;
                }
                for (lid, &st) in &out_states[p.0] {
                    joined
                        .entry(*lid)
                        .and_modify(|cur| {
                            if st == VarState::Moved {
                                *cur = VarState::Moved;
                            }
                        })
                        .or_insert(st);
                }
            }
            in_states[bb_idx] = joined.clone();
            let mut cur = joined;
            let _ = simulate_block(&f.blocks[bb_idx], &f.locals, &mut cur, true, None);
            if cur != out_states[bb_idx] {
                out_states[bb_idx] = cur;
                changed = true;
            }
        }
    }

    for bb_idx in 0..n {
        if !reachable[bb_idx] {
            continue;
        }
        let mut cur = in_states[bb_idx].clone();
        simulate_block(
            &f.blocks[bb_idx],
            &f.locals,
            &mut cur,
            strict,
            Some(warnings),
        )?;
    }

    Ok(())
}

fn simulate_block(
    bb: &BasicBlock,
    locals: &[MirLocal],
    states: &mut HashMap<LocalId, VarState>,
    strict: bool,
    mut warnings: Option<&mut Vec<(String, Span)>>,
) -> Result<(), (String, Span)> {
    for stmt in &bb.stmts {
        match stmt {
            MirStmt::Assign { local, rvalue, .. } => {
                check_rvalue(rvalue, locals, states, strict, warnings.as_deref_mut())?;
                states.insert(*local, VarState::Owned);
            }
            MirStmt::FieldAssign { target, value, .. } => {
                check_operand(target, locals, states, strict, warnings.as_deref_mut())?;
                check_operand(value, locals, states, strict, warnings.as_deref_mut())?;
            }
            MirStmt::IndexAssign {
                target,
                index,
                value,
                ..
            } => {
                check_operand(target, locals, states, strict, warnings.as_deref_mut())?;
                check_operand(index, locals, states, strict, warnings.as_deref_mut())?;
                check_operand(value, locals, states, strict, warnings.as_deref_mut())?;
            }
            MirStmt::Call { args, .. } => {
                check_call_aliasing(args, locals)?;
                for a in args {
                    check_operand(a, locals, states, strict, warnings.as_deref_mut())?;
                }
            }
            MirStmt::Eval(rv, _) => {
                check_rvalue(rv, locals, states, strict, warnings.as_deref_mut())?;
            }
            MirStmt::Drop { .. } => {}
        }
    }

    match &bb.terminator {
        Terminator::Branch { cond, .. } => {
            check_operand(cond, locals, states, strict, warnings.as_deref_mut())?;
        }
        Terminator::Return(Some(op)) => {
            check_operand(op, locals, states, strict, warnings)?;
        }
        Terminator::Goto(_) | Terminator::Return(None) | Terminator::Unreachable => {}
    }

    Ok(())
}

fn check_rvalue(
    rv: &MirRvalue,
    locals: &[MirLocal],
    states: &mut HashMap<LocalId, VarState>,
    strict: bool,
    mut warnings: Option<&mut Vec<(String, Span)>>,
) -> Result<(), (String, Span)> {
    match rv {
        MirRvalue::Use(op) | MirRvalue::Unary(op) | MirRvalue::FieldAccess { target: op } => {
            check_operand(op, locals, states, strict, warnings)
        }
        MirRvalue::ListLit(ops) | MirRvalue::StructInit(ops) => {
            for op in ops {
                check_operand(op, locals, states, strict, warnings.as_deref_mut())?;
            }
            Ok(())
        }
        MirRvalue::DictLit(entries) => {
            for (k, v) in entries {
                check_operand(k, locals, states, strict, warnings.as_deref_mut())?;
                check_operand(v, locals, states, strict, warnings.as_deref_mut())?;
            }
            Ok(())
        }
        MirRvalue::Index { target, index } => {
            check_operand(target, locals, states, strict, warnings.as_deref_mut())?;
            check_operand(index, locals, states, strict, warnings)
        }
        MirRvalue::Binary { lhs, rhs, .. } => {
            check_operand(lhs, locals, states, strict, warnings.as_deref_mut())?;
            check_operand(rhs, locals, states, strict, warnings)
        }
        MirRvalue::MethodCall { target, args, .. } => {
            check_operand(target, locals, states, strict, warnings.as_deref_mut())?;
            for a in args {
                check_operand(a, locals, states, strict, warnings.as_deref_mut())?;
            }
            Ok(())
        }
        MirRvalue::Call { args, .. } => {
            check_call_aliasing(args, locals)?;
            for a in args {
                check_operand(a, locals, states, strict, warnings.as_deref_mut())?;
            }
            Ok(())
        }
    }
}

fn check_call_aliasing(args: &[MirOperand], locals: &[MirLocal]) -> Result<(), (String, Span)> {
    let mut mut_borrowed: HashSet<LocalId> = HashSet::new();
    let mut any_borrowed: HashSet<LocalId> = HashSet::new();

    for op in args {
        match *op {
            MirOperand::Borrow(lid, Ownership::MutRef, span) => {
                if any_borrowed.contains(&lid) || mut_borrowed.contains(&lid) {
                    return Err((
                        format!(
                            "cannot borrow '{}' as mutable more than once at a time",
                            locals[lid.0].name
                        ),
                        span,
                    ));
                }
                mut_borrowed.insert(lid);
                any_borrowed.insert(lid);
            }
            MirOperand::Borrow(lid, Ownership::Ref, span) => {
                if mut_borrowed.contains(&lid) {
                    return Err((
                        format!(
                            "cannot borrow '{}' as immutable because it is also borrowed as mutable",
                            locals[lid.0].name
                        ),
                        span,
                    ));
                }
                any_borrowed.insert(lid);
            }
            MirOperand::Move(lid, _) | MirOperand::Copy(lid, _) => {
                any_borrowed.insert(lid);
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_operand(
    op: &MirOperand,
    locals: &[MirLocal],
    states: &mut HashMap<LocalId, VarState>,
    strict: bool,
    warnings: Option<&mut Vec<(String, Span)>>,
) -> Result<(), (String, Span)> {
    let (lid, is_move, span) = match *op {
        MirOperand::Move(lid, span) => (lid, true, span),
        MirOperand::Copy(lid, span) | MirOperand::Borrow(lid, _, span) => (lid, false, span),
        MirOperand::Const => return Ok(()),
    };

    if let Some(state) = states.get_mut(&lid) {
        if *state == VarState::Moved {
            let info = &locals[lid.0];
            if strict {
                return Err((format!("use of moved value '{}'", info.name), span));
            } else if let Some(w) = warnings {
                w.push((
                    format!("auto-wrapped '{}' in Rc[{}] for shared ownership", info.name, info.ty),
                    span,
                ));
            }
            return Ok(());
        }
        if is_move && !is_copy(&locals[lid.0].ty) {
            *state = VarState::Moved;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mayon_hir::lower;
    use mayon_lexer::tokenize;
    use mayon_parser::parse;
    use mayon_typeck::check;

    fn build_mir(src: &str) -> MirProgram {
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = check(&hir).unwrap();
        lower_to_mir(&typed)
    }

    #[test]
    fn test_mir_cfg_lowering_and_explicit_drops() {
        let src = "\
def main() -> int:
    let nums = [1, 2, 3]
    if nums.len() > 0:
        let inner = [4, 5]
        return inner.len()
    return nums.len()
";
        let mir = build_mir(src);
        let f = &mir.functions[0];
        assert!(f.blocks.len() >= 3);
        let drop_count: usize = f
            .blocks
            .iter()
            .flat_map(|b| &b.stmts)
            .filter(|s| matches!(s, MirStmt::Drop { .. }))
            .count();
        assert!(drop_count >= 2);
    }

    #[test]
    fn test_mir_catches_use_after_move_in_loop() {
        let src = "\
def consume(s: own str) -> int:
    return 1

def main() -> int:
    let s = \"hello\"
    let mut i = 0
    while i < 2:
        consume(s)
        i += 1
    return 0
";
        let mir = build_mir(src);
        let err = check_mir_borrows(&mir, true).unwrap_err();
        assert!(err.0.contains("use of moved value"));
    }

    #[test]
    fn test_mir_reinit_after_move_is_valid() {
        let src = "\
def consume(s: own str) -> int:
    return 1

def main() -> int:
    let mut s = \"a\"
    let mut i = 0
    while i < 2:
        consume(s)
        s = \"b\"
        i += 1
    return 0
";
        let mir = build_mir(src);
        let warnings = check_mir_borrows(&mir, true).unwrap();
        assert!(warnings.is_empty());
    }
}
