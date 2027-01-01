fn make_tree(depth: i64, lefts: &mut Vec<i64>, rights: &mut Vec<i64>) -> i64 {
    if depth <= 0 {
        return -1;
    }
    let l = make_tree(depth - 1, lefts, rights);
    let r = make_tree(depth - 1, lefts, rights);
    let id = lefts.len() as i64;
    lefts.push(l);
    rights.push(r);
    id
}

fn check_tree(id: i64, lefts: &[i64], rights: &[i64]) -> i64 {
    if id < 0 {
        return 1;
    }
    let u = id as usize;
    1 + check_tree(lefts[u], lefts, rights) + check_tree(rights[u], lefts, rights)
}

fn main() {
    let least = 4i64;
    let most = 18i64;
    let mut total = 0i64;

    {
        let mut tl = Vec::with_capacity(524288);
        let mut tr = Vec::with_capacity(524288);
        let top = make_tree(most + 1, &mut tl, &mut tr);
        total += check_tree(top, &tl, &tr);
    }

    {
        let mut kl = Vec::with_capacity(262144);
        let mut kr = Vec::with_capacity(262144);
        let kept = make_tree(most, &mut kl, &mut kr);

        let mut depth = least;
        while depth <= most {
            let rounds = 1i64 << (most - depth + least);
            let cap = (1u64 << depth) as usize;
            for _ in 0..rounds {
                let mut nl = Vec::with_capacity(cap);
                let mut nr = Vec::with_capacity(cap);
                let node = make_tree(depth, &mut nl, &mut nr);
                total += check_tree(node, &nl, &nr);
            }
            depth += 2;
        }

        total += check_tree(kept, &kl, &kr);
    }

    println!("{}", total);
}
