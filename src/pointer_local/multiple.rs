//! Bounded multi-pointer source profile: independent owner/acquire/read/release
//! events may interleave, preserving source declaration order. Names stay
//! disjoint. Bounded structured releases may have intermediate exact joins.
use super::{failure, is_word, Cursor, R};
use super::checked::{Assignment, Guard, Receipt};
use crate::ast::BinOp;
use super::lifetime::{Block, CopySlot, Event, Exit, Handle, Lane, Place};
use crate::lexer::{Tok, Token};

fn fresh(names: &mut Vec<String>, token: &Token) -> R<()> {
    let name = Cursor::name_of(token);
    if names.iter().any(|n| n == name) {
        return Err(failure(token.pos, "E_POINTER_ALIAS", "pointer-local names must be distinct"));
    }
    names.push(name.to_owned());
    Ok(())
}

fn lookup(names: &[String], token: &Token) -> R<usize> {
    names.iter().position(|n| n == Cursor::name_of(token))
        .ok_or_else(|| failure(token.pos, "E_POINTER_AUTHORITY", "unknown pointer-local binding"))
}

pub(super) fn lower(tokens: &[Token], count: usize) -> R<(Vec<Token>, Option<Receipt>)> {
    let mut c = Cursor { tokens, at: 0 };
    let pos = c.token().pos;
    if !(2..=8).contains(&count) {
        return Err(failure(pos, "E_POINTER_PROFILE", "multiple local pointer limit"));
    }
    c.word("pub", "E_POINTER_PROFILE")?;
    c.word("fnc", "E_POINTER_PROFILE")?;
    c.word("main", "E_POINTER_PROFILE")?;
    c.eat(Tok::LParen, "E_POINTER_PROFILE")?;
    c.eat(Tok::RParen, "E_POINTER_PROFILE")?;
    c.eat(Tok::Colon, "E_POINTER_PROFILE")?;
    c.word("int", "E_POINTER_TYPE")?;
    c.eat(Tok::LBrace, "E_POINTER_PROFILE")?;
    let mut lowered = tokens[..c.at].to_vec();
    let mut names = Vec::new();
    let mut owners = Vec::new();
    let mut owner_literals = Vec::new();
    let mut handles = Vec::new();
    let mut handle_owners = Vec::new();
    let mut copies = Vec::new();
    let mut read_owners = Vec::new();
    let mut events = Vec::new();
    let lanes: Vec<Lane> = (0..count).map(|i| Lane {
        place: Place((3*i) as u32),
        handle: Handle((3*i+1) as u32),
        copy: CopySlot((3*i+2) as u32),
    }).collect();
    let mut assignments = Vec::new();
    let mut released = Vec::new();
    // At most four lifecycle statements per declared lane. Every operation
    // resolves an earlier declaration; no speculative forward lookup.
    for _ in 0..4*count {
        let start = c.at;
        if is_word(&c.token().tok, "let") {
            if owners.len() == count { return Err(failure(c.token().pos, "E_POINTER_PROFILE", "too many local owners")); }
            let i = owners.len();
            c.word("let", "E_POINTER_PLACE")?;
            let owner = c.ident()?;
            fresh(&mut names, &owner)?;
            owners.push(Cursor::name_of(&owner).to_owned());
            c.eat(Tok::Colon, "E_POINTER_PLACE")?;
            c.word("int", "E_POINTER_TYPE")?;
            c.eat(Tok::Assign, "E_POINTER_PLACE")?;
            let literal = match &c.token().tok {
                Tok::Int(Some(n)) if *n <= i64::MAX as u64 => *n,
                _ => return Err(failure(c.token().pos, "E_POINTER_UNINITIALIZED", "expected initialized signed integer place")),
            };
            owner_literals.push(literal);
            c.at += 1;
            c.eat(Tok::Semi, "E_POINTER_PLACE")?;
            lowered.extend_from_slice(&tokens[start..c.at]);
            assignments.push(Assignment::Owner(i));
            events.push(Event::Init(lanes[i].place));
        } else if is_word(&c.token().tok, "val") {
            c.word("val", "E_POINTER_PROFILE")?;
            if is_word(&c.token().tok, "Pointer") {
                if handles.len() == count { return Err(failure(c.token().pos, "E_POINTER_PROFILE", "too many handles")); }
                c.word("Pointer", "E_POINTER_TYPE")?;
                c.eat(Tok::Lt, "E_POINTER_TYPE")?;
                c.word("int", "E_POINTER_TYPE")?;
                c.eat(Tok::Gt, "E_POINTER_TYPE")?;
                let handle = c.ident()?;
                fresh(&mut names, &handle)?;
                handles.push(Cursor::name_of(&handle).to_owned());
                c.eat(Tok::Assign, "E_POINTER_PROFILE")?;
                c.operation("ref")?;
                let source = c.place()?;
                let i = lookup(&owners, &source)?;
                if handle_owners.contains(&i) {
                    return Err(failure(source.pos, "E_POINTER_ALIAS", "multiple handles cannot alias the same owner"));
                }
                handle_owners.push(i);
                c.eat(Tok::Semi, "E_POINTER_PROFILE")?;
                events.push(Event::Acquire(lanes[i].place, lanes[i].handle));
            } else {
                if copies.len() == count { return Err(failure(c.token().pos, "E_POINTER_PROFILE", "too many copied bindings")); }
                let copy_index = copies.len();
                let copy = c.ident()?;
                fresh(&mut names, &copy)?;
                copies.push(Cursor::name_of(&copy).to_owned());
                c.eat(Tok::Assign, "E_POINTER_PROFILE")?;
                let rhs = c.token().pos;
                c.operation("deref")?;
                let handle = c.place()?;
                let i = handle_owners[lookup(&handles, &handle)?];
                if read_owners.contains(&i) || released.contains(&i) {
                    return Err(failure(handle.pos, "E_POINTER_LIFETIME", "each live handle must be read exactly once"));
                }
                read_owners.push(i);
                let semi = c.eat(Tok::Semi, "E_POINTER_PROFILE")?;
                events.push(Event::Read(lanes[i].handle, lanes[i].copy));
                assignments.push(Assignment::Copy(copy_index));
                lowered.extend_from_slice(&tokens[start..start+3]);
                lowered.push(Token { tok: Tok::Ident(owners[i].clone()), pos: rhs });
                lowered.push(semi);
            }
        } else if is_word(&c.token().tok, "unref") || is_word(&c.token().tok, "rt") {
            c.operation("unref")?;
            let handle = c.place()?;
            let i = handle_owners[lookup(&handles, &handle)?];
            if !read_owners.contains(&i) || released.contains(&i) {
                return Err(failure(handle.pos, "E_POINTER_LIFETIME", "release requires a live handle after its single read"));
            }
            released.push(i);
            c.eat(Tok::Semi, "E_POINTER_LIFETIME")?;
            events.push(Event::Release(lanes[i].handle));
        } else { break; }
    }
    if owners.len()!=count || handles.len()!=count || copies.len()!=count {
        return Err(failure(c.token().pos, "E_POINTER_LIFETIME", "incomplete local pointer declarations or reads"));
    }
    let mut branch_blocks = Vec::new();
    let guard = if is_word(&c.token().tok, "if") {
        branch_blocks.push((std::mem::take(&mut events), Exit::Return));
        let context=ReleaseContext{copies:&copies,read_owners:&read_owners,lanes:&lanes,
            handles:&handles,handle_owners:&handle_owners};
        let initial=released.iter().fold(0u8,|mask,&i|mask|(1u8<<i));
        let (guard,_,final_mask)=context.sequence(&mut c,&mut lowered,&mut branch_blocks,0,1,initial)?;
        if u16::from(final_mask)!=(1u16<<count)-1 {
            return Err(failure(c.token().pos,"E_POINTER_LIFETIME","all handles must be released before scalar effects or return"));
        }
        guard
    } else {
        if released.len()!=count {
            return Err(failure(c.token().pos,"E_POINTER_LIFETIME","all handles must be released before scalar effects or return"));
        }
        None
    };
    let mut tail_events = Vec::new();
    let tail = c.at;
    let copy_names: Vec<&str> = copies.iter().map(String::as_str).collect();
    let mut prints = 0;
    let mut tail_copy_masks = Vec::new();
    let mut tail_exprs = Vec::new();
    while is_word(&c.token().tok, "stdio") {
        if prints == 8 {
            return Err(failure(c.token().pos, "E_POINTER_PROFILE", "post-release print limit"));
        }
        prints += 1;
        c.word("stdio", "E_POINTER_PROFILE")?;
        c.eat(Tok::Dot, "E_POINTER_PROFILE")?;
        c.word("println", "E_POINTER_PROFILE")?;
        c.eat(Tok::LParen, "E_POINTER_PROFILE")?;
        let (used, expr) = c.copied_scalars_expr(&copy_names, Tok::RParen, "E_POINTER_AUTHORITY")?;
        tail_copy_masks.push(used);
        tail_exprs.push(expr);
        c.eat(Tok::RParen, "E_POINTER_PROFILE")?;
        c.eat(Tok::Semi, "E_POINTER_PROFILE")?;
        for (j, &i) in read_owners.iter().enumerate() {
            if used & (1 << j) != 0 { tail_events.push(Event::UseCopy(lanes[i].copy)); }
        }
        tail_events.push(Event::Effect);
    }
    c.word("return", "E_POINTER_LIFETIME")?;
    let (used, expr) = c.copied_scalars_expr(&copy_names, Tok::Semi, "E_POINTER_ESCAPE")?;
    tail_copy_masks.push(used);
    tail_exprs.push(expr);
    for (j, &i) in read_owners.iter().enumerate() {
        if used & (1 << j) != 0 { tail_events.push(Event::UseCopy(lanes[i].copy)); }
    }
    c.eat(Tok::Semi, "E_POINTER_LIFETIME")?;
    c.eat(Tok::RBrace, "E_POINTER_LIFETIME")?;
    c.eat(Tok::Eof, "E_POINTER_LIFETIME")?;
    if c.at != tokens.len() {
        return Err(failure(pos, "E_POINTER_ESCAPE", "unexpected additional declarations"));
    }
    let verification = if guard.is_some() {
        let last=branch_blocks.last_mut().ok_or_else(||failure(pos,"E_POINTER_LIFETIME","missing release continuation"))?;
        last.0.extend(tail_events);
        last.1=Exit::Return;
        let blocks:Vec<_>=branch_blocks.iter().map(|(events,exit)|Block{events,exit:*exit}).collect();
        super::proof::Proof::new(&lanes,&blocks)
    } else {
        events.extend(tail_events);
        super::proof::Proof::new(&lanes, &[Block { events: &events, exit: Exit::Return }])
    };
    let lifetime_proof = verification.map_err(|_| failure(pos, "E_POINTER_LIFETIME", "multiple pointer lifetime proof failed"))?;
    lowered.extend_from_slice(&tokens[tail..]);
    Ok((lowered, Some(Receipt { owner_literals, read_owners, assignments, tail_copy_masks, tail_exprs, prints, guard, lifetime_proof, pos })))
}

struct ReleaseContext<'a> {
    copies: &'a [String], read_owners: &'a [usize], lanes: &'a [Lane],
    handles: &'a [String], handle_owners: &'a [usize],
}
impl ReleaseContext<'_> {
    fn block(&self,c:&Cursor<'_>,blocks:&mut Vec<(Vec<Event>,Exit)>)->R<usize>{
        let i=blocks.len();
        if i>=64 {return Err(failure(c.token().pos,"E_POINTER_PROFILE","release graph block budget"));}
        blocks.push((Vec::new(),Exit::Return));Ok(i)
    }
    // Only consuming releases and structured if/else are admitted. Each
    // branch sees its own incoming mask and must agree exactly at its join.
    fn sequence(&self,c:&mut Cursor<'_>,lowered:&mut Vec<Token>,blocks:&mut Vec<(Vec<Event>,Exit)>,
        index:usize,depth:usize,mut released:u8)->R<(Option<Guard>,usize,u8)>{
        while is_word(&c.token().tok,"unref") || is_word(&c.token().tok,"rt") {
            c.operation("unref")?;
            let h=c.place()?;
            let i=self.handle_owners[lookup(self.handles,&h)?];
            let bit=1u8<<i;
            if released&bit!=0 {return Err(failure(h.pos,"E_POINTER_LIFETIME","duplicate consuming release"));}
            released|=bit;
            c.eat(Tok::Semi,"E_POINTER_LIFETIME")?;
            blocks[index].0.push(Event::Release(self.lanes[i].handle));
        }
        if !is_word(&c.token().tok,"if"){return Ok((None,index,released));}
        let (mut guard,join,joined)=self.branch(c,lowered,blocks,index,depth,released)?;
        let (next,end,final_mask)=self.sequence(c,lowered,blocks,join,depth,joined)?;
        guard.next=next.map(Box::new);
        Ok((Some(guard),end,final_mask))
    }
    fn branch(&self,c:&mut Cursor<'_>,lowered:&mut Vec<Token>,blocks:&mut Vec<(Vec<Event>,Exit)>,
        index:usize,depth:usize,released:u8)->R<(Guard,usize,u8)>{
        if depth>4 {return Err(failure(c.token().pos,"E_POINTER_PROFILE","release branch nesting budget"));}
        let start=c.at;
        c.word("if","E_POINTER_LIFETIME")?;
        let tested=c.ident()?;
        let copy_index=lookup(self.copies,&tested)?;
        if released & (1u8<<self.read_owners[copy_index])!=0 {
            return Err(failure(tested.pos,"E_POINTER_LIFETIME","release guard requires a copied value of a still-live handle"));
        }
        let op=match &c.token().tok {
            Tok::Lt=>BinOp::Lt,Tok::Le=>BinOp::Le,Tok::Gt=>BinOp::Gt,Tok::Ge=>BinOp::Ge,
            _=>return Err(failure(c.token().pos,"E_POINTER_PROFILE","guard requires a total integer comparison")),
        };
        c.at+=1;
        let limit=match &c.token().tok {
            Tok::Int(Some(n)) if *n<=i64::MAX as u64=>*n as i64,
            _=>return Err(failure(c.token().pos,"E_POINTER_PROFILE","guard requires a nonnegative signed int literal")),
        };
        c.at+=1;
        c.eat(Tok::LBrace,"E_POINTER_LIFETIME")?;
        lowered.extend_from_slice(&c.tokens[start..c.at]);
        let left=self.block(c,blocks)?;
        let (yes,left_end,left_mask)=self.sequence(c,lowered,blocks,left,depth+1,released)?;
        lowered.push(c.eat(Tok::RBrace,"E_POINTER_LIFETIME")?);
        lowered.push(c.word("else","E_POINTER_LIFETIME")?);
        lowered.push(c.eat(Tok::LBrace,"E_POINTER_LIFETIME")?);
        let right=self.block(c,blocks)?;
        let (no,right_end,right_mask)=self.sequence(c,lowered,blocks,right,depth+1,released)?;
        lowered.push(c.eat(Tok::RBrace,"E_POINTER_LIFETIME")?);
        if left_mask!=right_mask {return Err(failure(c.token().pos,"E_POINTER_LIFETIME","release branch states disagree at join"));}
        let join=self.block(c,blocks)?;
        blocks[left_end].1=Exit::Jump(join);
        blocks[right_end].1=Exit::Jump(join);
        blocks[index].0.push(Event::GuardCopy(self.lanes[self.read_owners[copy_index]].copy));
        blocks[index].1=Exit::Branch(left,right);
        Ok((Guard{copy_index,op,limit,yes:yes.map(Box::new),no:no.map(Box::new),next:None},join,left_mask))
    }
}
