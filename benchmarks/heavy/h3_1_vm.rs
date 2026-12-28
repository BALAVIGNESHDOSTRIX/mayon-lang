// H3-1: Bytecode VM Interpreter (10,000,000 instructions, tagged enum + match)

#[derive(Clone, Copy)]
enum Op {
    Push(i64),
    Add,
    Sub,
    Mul,
    Dup,
    Swap,
    Mod(i64),
}

fn run_vm(iters: usize) -> i64 {
    let prog = vec![
        Op::Push(3),
        Op::Add,
        Op::Dup,
        Op::Push(7),
        Op::Mul,
        Op::Swap,
        Op::Push(5),
        Op::Add,
        Op::Add,
        Op::Push(11),
        Op::Mul,
        Op::Push(13),
        Op::Sub,
        Op::Dup,
        Op::Push(2),
        Op::Add,
        Op::Add,
        Op::Push(17),
        Op::Add,
        Op::Mod(1000003),
    ];

    let mut stack = vec![0_i64; 64];
    let plen = prog.len();
    let mut acc: i64 = 42;

    for _ in 0..iters {
        stack[0] = acc;
        let mut sp: usize = 1;
        let mut pc: usize = 0;
        while pc < plen {
            match prog[pc] {
                Op::Push(v) => {
                    stack[sp] = v;
                    sp += 1;
                }
                Op::Add => {
                    let b = stack[sp - 1];
                    let a = stack[sp - 2];
                    stack[sp - 2] = a + b;
                    sp -= 1;
                }
                Op::Sub => {
                    let b = stack[sp - 1];
                    let a = stack[sp - 2];
                    stack[sp - 2] = a - b;
                    sp -= 1;
                }
                Op::Mul => {
                    let b = stack[sp - 1];
                    let a = stack[sp - 2];
                    stack[sp - 2] = a * b;
                    sp -= 1;
                }
                Op::Dup => {
                    stack[sp] = stack[sp - 1];
                    sp += 1;
                }
                Op::Swap => {
                    stack.swap(sp - 1, sp - 2);
                }
                Op::Mod(m) => {
                    stack[sp - 1] = stack[sp - 1] % m;
                }
            }
            pc += 1;
        }
        acc = stack[sp - 1];
    }
    acc
}

fn main() {
    let res = run_vm(500_000);
    println!("{}", res);
}
