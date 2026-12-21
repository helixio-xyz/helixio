//! Append-only expression storage. Indices always refer to earlier nodes.
//! A builder belongs to one callback. Only the frozen graph survives for replay.
use helixrs::qad::{Evaluator, Real};

#[derive(Clone, Copy, Debug)]
pub(super) enum Unary {
    Neg,
    Abs,
    Exponential,
    Ln,
    Sqrt,
    Sin,
    Cos,
    Density,
    Cdf,
    Quantile,
    Power(i32),
}
impl Unary {
    pub(super) fn apply<R: Real<Value = f64>>(self, x: R) -> R {
        match self {
            Self::Neg => -x,
            Self::Abs => x.magnitude(),
            Self::Exponential => x.exponential(),
            Self::Ln => x.ln(),
            Self::Sqrt => x.sqrt(),
            Self::Sin => x.sin(),
            Self::Cos => x.cos(),
            Self::Density => x.normal_density(),
            Self::Cdf => x.normal_cdf(),
            Self::Quantile => x.normal_quantile(),
            Self::Power(k) => x.raise_integer(k),
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Power,
}
impl Binary {
    pub(super) fn apply<R: Real<Value = f64>>(self, x: R, y: R) -> R {
        match self {
            Self::Add => x + y,
            Self::Sub => x - y,
            Self::Mul => x * y,
            Self::Div => x / y,
            Self::Power => x.raise_to(y),
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum Node {
    Input(usize),
    Constant(f64),
    Unary(Unary, usize),
    Binary(Binary, usize, usize),
}
impl Node {
    fn eval<R: Real<Value = f64> + Copy>(self, x: &[R], values: &[R]) -> R {
        match self {
            Self::Input(i) => x[i],
            Self::Constant(c) => R::from(c),
            Self::Unary(op, i) => op.apply(values[i]),
            Self::Binary(op, i, j) => op.apply(values[i], values[j]),
        }
    }
}

#[derive(Default)]
pub(super) struct Builder {
    nodes: Vec<Node>,
    values: Vec<f64>,
}
impl Builder {
    pub(super) fn new(x: &[f64]) -> Self {
        Self {
            nodes: (0..x.len()).map(Node::Input).collect(),
            values: x.to_vec(),
        }
    }
    pub(super) fn value(&self, i: usize) -> f64 {
        self.values[i]
    }
    pub(super) fn append(&mut self, node: Node) -> Option<usize> {
        let value = node.eval(&[], &self.values);
        if !value.is_finite() {
            return None;
        }
        let i = self.nodes.len();
        self.nodes.push(node);
        self.values.push(value);
        Some(i)
    }
    pub(super) fn freeze(self, outputs: Vec<usize>) -> Graph {
        Graph {
            nodes: self.nodes,
            outputs,
        }
    }
}
pub(super) struct Graph {
    nodes: Vec<Node>,
    pub(super) outputs: Vec<usize>,
}
impl Evaluator for Graph {
    fn evaluate<R: Real<Value = f64> + Copy>(&self, x: &[R]) -> Vec<R> {
        let mut values = Vec::with_capacity(self.nodes.len());
        for &node in &self.nodes {
            values.push(node.eval(x, &values));
        }
        self.outputs.iter().map(|&i| values[i]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helixrs::qad::{FirstOrderForward, SecondOrderForward};
    #[test]
    fn replay_preserves_constant_and_repeated_outputs() {
        let mut b = Builder::new(&[3., 4.]);
        let square = b.append(Node::Unary(Unary::Power(2), 0)).unwrap();
        let p = b.append(Node::Binary(Binary::Mul, square, 1)).unwrap();
        let c = b.append(Node::Constant(7.)).unwrap();
        assert_eq!(b.value(p), 36.);
        let f = b.freeze(vec![p, c, p]);
        assert_eq!(f.evaluate(&[3., 4.]), [36., 7., 36.]);
        let first = f.evaluate(&[
            FirstOrderForward::variable(3.),
            FirstOrderForward::constant(4.),
        ]);
        assert_eq!(
            first
                .iter()
                .map(FirstOrderForward::first_derivative)
                .collect::<Vec<_>>(),
            [24., 0., 24.]
        );
        let second = f.evaluate(&[
            SecondOrderForward::variable(3.),
            SecondOrderForward::constant(4.),
        ]);
        assert_eq!(
            second
                .iter()
                .map(SecondOrderForward::second_derivative)
                .collect::<Vec<_>>(),
            [8., 0., 8.]
        );
    }

    #[test]
    fn replay_matches_native_discounted_cash_flow() {
        use helixrs::qad::{hessian, pullback};
        let x = [0.03, 100.];
        let mut b = Builder::new(&x);
        let time = b.append(Node::Constant(-2.)).unwrap();
        let exponent = b.append(Node::Binary(Binary::Mul, time, 0)).unwrap();
        let discount = b.append(Node::Unary(Unary::Exponential, exponent)).unwrap();
        let price = b.append(Node::Binary(Binary::Mul, 1, discount)).unwrap();
        let graph = b.freeze(vec![price]);
        let (values, gradient) = pullback(&x, 1, &[1.], |a| graph.evaluate(a)).unwrap();
        let native = hessian(&x, |a| a[1] * (a[0] * -2.).exponential()).unwrap();
        assert_eq!(values, [native.value]);
        assert_eq!(gradient, native.gradient);
        let replay = hessian(&x, |a| graph.evaluate(a)[0]).unwrap();
        assert_eq!(replay.second.entries(), native.second.entries());
    }
}
