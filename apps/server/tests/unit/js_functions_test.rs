//! The functions of a JavaScript file: where each starts and ends, and its name.
//!
//! The names are the ones Sentry's `js-source-scopes` gives, unless a test says
//! otherwise.

use crate::common::fixtures::SHOP_BUNDLE;
use rstest::rstest;
use rustrak::services::js_functions::{Function, Part, Position, find_functions};

fn found(source: &str) -> Option<Vec<Function<'_>>> {
    let mut functions = Vec::new();
    find_functions(source, &mut |function| {
        functions.push(function);
        Some(())
    })?;
    functions.sort_by_key(|function| (function.start, std::cmp::Reverse(function.end)));
    Some(functions)
}

fn name(function: &Function) -> String {
    let parts = function.name.iter().map(|part| match part {
        Part::Text(text) => text.as_ref(),
        Part::Identifier(identifier) => identifier.text,
    });
    parts.collect()
}

/// The code between two positions, for a source in ASCII.
fn code(source: &str, start: Position, end: Position) -> &str {
    let offset = |position: Position| {
        let lines = source.split_inclusive('\n').take(position.line as usize);
        lines.map(str::len).sum::<usize>() + position.column as usize
    };
    &source[offset(start)..offset(end)]
}

/// Each function of a source in ASCII, from the outside in, as its name and
/// its code.
fn functions(source: &str) -> Vec<(String, &str)> {
    let functions = found(source).unwrap_or_else(|| panic!("refused {source}"));
    let functions = functions.iter();
    functions
        .map(|function| (name(function), code(source, function.start, function.end)))
        .collect()
}

fn names(source: &str) -> Vec<String> {
    functions(source)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// Where a function starts and ends. In each source, the function `f` is what
/// is between the guillemets.
#[rstest]
#[case::declaration("a();«function f(a,b){return{a}}»b()")]
#[case::generator("«function*f(){yield/}/}»")]
#[case::async_declaration("a;«async function f(){}»")]
#[case::async_on_the_line_before("async\n«function f(){}»")]
#[case::async_generator("«async function*f(){for await(let a of b){if(a){}}}»")]
#[case::expression("var f=«function(){}»,b=1")]
#[case::arrow("f=«()=>1»,b=2")]
#[case::arrow_of_one("f=«a=>a.b(1,2)»;b")]
#[case::arrow_with_body("f=«(a,b)=>{a,b}»,c=1")]
#[case::async_arrow("f=«async a=>await a»;b")]
#[case::async_arrow_with_parentheses("f=«async(a)=>{}»;b")]
#[case::arrow_in_a_call("a(f=«()=>b»)")]
#[case::arrow_in_an_array("[f=«()=>b»]")]
#[case::arrow_that_returns_an_object("f=«()=>({a:1})»;b")]
#[case::arrow_with_a_condition("f=«a=>a?b:c»,d")]
#[case::arrow_in_a_condition("a?f=«()=>b»:c")]
#[case::arrow_with_a_sequence_in_parentheses("f=«()=>(a,b)»,c")]
#[case::arrow_with_an_assignment("f=«a=>b=a»,c")]
#[case::arrow_before_a_line_break("f=«()=>a»\nb()")]
#[case::arrow_that_goes_on_after_a_line_break("f=«()=>a\n.b\n(c)»\nd")]
#[case::arrow_at_the_end("f=«()=>a»")]
#[case::arrow_with_a_template("f=«()=>`a${b}c`»;d")]
#[case::arrow_of_a_parameter_called_of("for(f=«async of/**/=>{}»;;){}")]
#[case::arrow_with_a_function_as_default("f=«(a={b:1},[c]=[1])=>a»;d")]
fn a_function_starts_and_ends(#[case] marked: &str) {
    let source = marked.replace(['«', '»'], "");
    let expected = &marked[marked.find('«').unwrap() + 2..marked.find('»').unwrap()];

    let functions = functions(&source);

    let (_, code) = functions.iter().find(|(name, _)| name == "f").unwrap();
    assert_eq!(*code, expected);
}

#[rstest]
#[case::none("(()=>1)()", &[""])]
#[case::own("function a(){}", &["a"])]
#[case::own_over_the_variable("var a=function b(){}", &["b"])]
#[case::own_after_the_object("a.b=function c(){}", &["a.c"])]
#[case::own_after_a_computed_member("a.b['c']=function d(){}", &["a.b.d"])]
#[case::variables("var a=()=>1,b=function(){}", &["a", "b"])]
#[case::declared_with_let("let a=()=>1;const b=()=>2", &["a", "b"])]
#[case::assigned("a=()=>1", &["a"])]
#[case::assigned_to_a_member("a.b.c=()=>1", &["a.b.c"])]
#[case::assigned_to_this("this.a=()=>1", &["this.a"])]
#[case::assigned_to_a_computed_member("a['b']=a[c]=a[0]=a[b+c]=()=>1", &["a[<computed>]"])]
#[case::string_member("a['b']=()=>1", &["a[\"b\"]"])]
#[case::variable_member("a[b].c=()=>1", &["a[b].c"])]
#[case::number_member("a[0]=()=>1", &["a[0]"])]
#[case::assigned_if_empty("a??=()=>1;b||=()=>2;c&&=()=>3", &["a", "b", "c"])]
#[case::assigned_to_a_call("a().b=()=>1", &[""])]
#[case::closest_assignment("a=b=()=>1", &["b"])]
#[case::through_a_call("var a=b(function(){})", &["a"])]
#[case::through_a_condition_with_a_number("a=b?.5:()=>1", &["a"])]
#[case::through_a_condition("a=b?()=>1:()=>2", &["a", "a"])]
#[case::only_on_its_side_of_a_condition("a?b=()=>1:()=>2", &["b", ""])]
#[case::not_after_a_comma("a=1,()=>2", &[""])]
#[case::not_after_a_semicolon("a=1;(()=>2)()", &[""])]
#[case::not_after_a_line_break("a=b\nc(()=>2)", &[""])]
#[case::not_before_an_operator_on_the_next_line("a=b\n!c(()=>1);a=b\n++c[()=>1]", &["", ""])]
#[case::not_of_a_return_on_the_line_before("function a(){return\n{b:()=>1}}", &["a", ""])]
#[case::not_of_a_parameter("function a(b=()=>1){}", &["a", ""])]
#[case::of_on_the_next_line("a=b\nof(()=>1)", &[""])]
#[case::not_of_a_comparison("a==b(()=>1);a>=b(()=>2);a!==b(()=>3)", &["", "", ""])]
#[case::not_of_the_function_around("a=()=>b(()=>1)", &["a", ""])]
#[case::not_of_a_pattern("let[a]=b(()=>1);let{c}=b(()=>1)", &["", ""])]
#[case::default_export("export default function(){}", &[""])]
#[case::default_export_of_an_object("export default{a(){}}", &["<object>.a"])]
fn a_function_is_named_by_what_it_is_assigned_to(#[case] source: &str, #[case] expected: &[&str]) {
    assert_eq!(names(source), expected);
}

#[rstest]
#[case::method("a={b(){}}", &["a.b"])]
#[case::property("a={b:()=>1,c:function(){}}", &["a.b", "a.c"])]
#[case::nested("a={b:{c(){}},d(){}}", &["a.b.c", "a.d"])]
#[case::without_a_name("a({b(){}})", &["<object>.b"])]
#[case::accessors("a={get b(){return 1},set b(c){}}", &["get a.b", "set a.b"])]
#[case::accessor_without_an_object("a({get b(){return 1}})", &["get b"])]
#[case::generators("a={*b(){},async*c(){},async d(){}}", &["a.b", "a.c", "a.d"])]
#[case::modifiers_as_names("a={get(){},set(){},async(){},static(){}}", &["a.get", "a.set", "a.async", "a.static"])]
#[case::modifiers_as_keys("a={get:()=>1,async:()=>2}", &["a.get", "a.async"])]
#[case::accessor_of_a_modifier("a={get get(){return 1},set async(b){}}", &["get a.get", "set a.async"])]
#[case::keywords("a={if(){},function(){},class:()=>1,default(){}}", &["a.if", "a.function", "a.class", "a.default"])]
#[case::text_and_numbers("a={'b c'(){},1(){}}", &["a.<\"b c\">", "a.<1>"])]
#[case::text_key_of_a_value("a={'b':()=>1}", &["a"])]
#[case::computed("a={[b](){},[c+d]:()=>1}", &["a.<computed>", "a"])]
#[case::after_a_spread("a={...b,c(){}}", &["a.c"])]
#[case::after_a_shorthand("a={b,c(){}}", &["a.c"])]
#[case::constructor("a={constructor(){}}", &["a.constructor"])]
fn a_function_is_named_by_its_object(#[case] source: &str, #[case] expected: &[&str]) {
    assert_eq!(names(source), expected);
}

/// The code of a constructor and of the fields runs when the class is made, so
/// both are in `new Class`.
#[rstest]
#[case::methods("class A{constructor(){}b(){}static c(){}}", &["new A", "A.b", "A.c"])]
#[case::quoted_constructor("class A{'constructor'(){}}", &["new A"])]
#[case::static_method_called_constructor("class A{static constructor(){}}", &["new A", "A.constructor"])]
#[case::accessors("class A{get b(){return 1}static set b(c){}}", &["new A", "get A.b", "set A.b"])]
#[case::private("class A{#b(){}get #c(){return 1}}", &["new A", "A.#b", "get A.#c"])]
#[case::generators("class A{*b(){}static async*c(){}}", &["new A", "A.b", "A.c"])]
#[case::fields("class A{b=()=>1;static c=()=>2;#d=()=>3}", &["new A", "A", "A", "A"])]
#[case::fields_on_lines("class A{b=1\nc\nd(){}\nstatic\ne(){}}", &["new A", "A.d", "A.e"])]
#[case::accessor_on_two_lines("class A{get\nb(){return 1}}", &["new A", "get A.b"])]
#[case::field_called_get("class A{get\n*b(){}}", &["new A", "A.b"])]
#[case::fields_called_as_modifiers("class A{get;static;set=()=>1;async\nb(){}}", &["new A", "A", "A.b"])]
#[case::static_block("class A{static{a(()=>1)}b(){}}", &["new A", "A", "A.b"])]
#[case::computed("class A{[b](){}static[c](){}get[d](){return 1}}", &["new A", "A.<computed>", "A.<computed>", "get A.<computed>"])]
#[case::expression("a=class{b(){}}", &["new a", "a.b"])]
#[case::expression_with_a_name("a=class B{c(){}}", &["new a.B", "a.B.c"])]
#[case::without_a_name("a(class{b(){}})", &["", "b"])]
#[case::subclass("class A extends B{c(){}}", &["new A", "A.c"])]
#[case::subclass_of_a_call("class A extends b({c(){}}){d(){}}", &["new A", "<object>.c", "A.d"])]
#[case::subclass_of_a_member_of_an_object("class A extends{}.b{c(){}}", &["new A", "A.c"])]
#[case::subclass_of_a_class("class A extends class{b(){}}{c(){}}", &["new A", "", "b", "A.c"])]
#[case::default_export("export default class{a(){}}", &["", "a"])]
#[case::decorated("@a@b.c(()=>1)@(d)class A{b(){}}", &["", "new A", "A.b"])]
#[case::decorated_members("class A{@a b(){}@a.b(c)static d(){}@a()['e'](){}@(a)get f(){return 1}@a #g(){}}", &["new A", "A.b", "A.d", "A.<computed>", "get A.f", "A.#g"])]
#[case::decorated_fields("class A{@a b=()=>1;c=1\n@a d(){}e\n@a()\nf(){}}", &["new A", "A", "A.d", "A.f"])]
#[case::decorated_expression("a=@b class{c(){}}", &["new a", "a.c"])]
#[case::decorated_export("export default @a class{b(){}}", &["", "b"])]
#[case::inside_a_constructor("class A{constructor(){a(()=>1)}}", &["new A", ""])]
fn a_function_is_named_by_its_class(#[case] source: &str, #[case] expected: &[&str]) {
    assert_eq!(names(source), expected);
}

/// `js-source-scopes` leaves these out, or runs two names together.
#[rstest]
#[case::method_of_a_member("a.b={c(){}}", &["a.b.c"])]
#[case::private_member("class A{b(){this.#c=()=>1}}", &["new A", "A.b", "this.#c"])]
#[case::default_value("function a(b,{c=()=>1}){}", &["a", ""])]
fn a_name_sentry_gets_wrong_is_right(#[case] source: &str, #[case] expected: &[&str]) {
    assert_eq!(names(source), expected);
}

/// The braces and quotes in these are not code. Taken for it, they would hide
/// the function after them or refuse the file.
#[rstest]
#[case::text(r#"a="}'{",b='"\'}'"#)]
#[case::text_on_two_lines("a='b\\\n}'")]
#[case::text_on_two_windows_lines("a='b\\\r\n}'")]
#[case::template("a=`}'${b}\"{`")]
#[case::template_with_an_object("a=`${{b:{}}}}`")]
#[case::template_in_a_template("a=`${`}${b}`}`")]
#[case::template_with_escapes(r"a=`\`\${`")]
#[case::tagged_template("a.b`{`")]
#[case::line_comment("a//}'`\n")]
#[case::html_comment("a<!-- it's }")]
#[case::html_comment_at_the_start("  --> it's }")]
#[case::end_of_an_html_comment("a()\n/**/ --> it's }")]
#[case::comment("a/*}'`*/")]
#[case::regex("a=/}'`/g")]
#[case::regex_with_a_slash("a=/[/}]\\/}/")]
#[case::regex_after_return("function b(){return/}/}")]
#[case::regex_after_an_operator("a=b&&/}/")]
#[case::regex_after_a_condition("if(a)/}/.test(b)")]
#[case::regex_after_a_block("if(a){}/}/.test(b)")]
#[case::regex_after_a_declaration("function b(){}/}/.test(b)")]
#[case::regex_after_a_word("typeof/}/")]
#[case::regex_after_an_arrow("a=()=>/}/")]
#[case::regex_in_a_loop("for(a of/}/[b]());")]
#[case::regex_after_an_async_loop("async function b(){for await(a of c)/}/.test(a)}")]
#[case::regex_in_a_loop_on_two_lines("let a;for(a\nof /}/[b]());")]
#[case::regex_after_break("for(;;){break\n/}/.a}")]
#[case::regex_after_break_with_a_label("a:for(;;){break a\n/}/.a}")]
#[case::regex_after_debugger("debugger\n/}/.a")]
#[case::regex_after_do_while("do a();while(b)/}/.c")]
#[case::regex_with_sets(r"a=/[[a-z]--[}]]/v")]
#[case::regex_after_yield("function*b(){yield/}/}")]
#[case::division_after_a_class("a=class{}/c;d='}/'")]
#[case::division_after_let("let=1;a=let/c;d='}/'")]
#[case::comments_around_an_arrow("a=(b)/*{*/=>/*}*/{c}")]
#[case::regex_after_case("switch(a){case/}/:}")]
#[case::division("a=b/c;d='}/'")]
#[case::division_after_parentheses("a=(b)/c;d='}/'")]
#[case::division_after_brackets("a=b[0]/c;d='}/'")]
#[case::division_after_an_object("a={}/c;d='}/'")]
#[case::division_after_a_function("a=function(){}/c;d='}/'")]
#[case::division_after_an_increment("a=b++/c;d='}/'")]
#[case::division_after_a_property("a=b.return/c;d='}/'")]
#[case::division_after_this("a=this/c;d='}/'")]
#[case::division_after_a_template("a=`b`/c;d='}/'")]
#[case::division_on_the_next_line("a=b\n/c;d='}/'")]
#[case::division_assigned("a/=b;d='}/'")]
fn braces_outside_the_code_do_not_count(#[case] before: &str) {
    let source = format!("{before}\n;function last(){{a}}b()");
    assert_eq!(
        functions(&source).pop().unwrap(),
        ("last".into(), "function last(){a}")
    );
}

/// Syntax around a function that could be taken for something else.
#[rstest]
#[case::label("a:{b:for(;;){}}")]
#[case::block_with_a_label("{a:1}")]
#[case::cases("switch(a){case 1:{}case b?c:d:{}default:{}}")]
#[case::do_while("do{}while(a)")]
#[case::do_while_without_braces("do a();while(b)")]
#[case::try_catch("try{}catch{}finally{}try{}catch(a){}")]
#[case::call_of_catch("a.catch({b:1}).finally({})")]
#[case::condition_with_a_number("a=b?.5:c")]
#[case::optional_chaining("a?.b?.[c]?.(d)")]
#[case::optional_chaining_with_keywords("a?.class.function.if(b)")]
#[case::numbers("a=1..b+1.5.c+.5+1e+5+0xe+1+1_000n+0b1")]
#[case::async_as_a_name("async(a);async=1;async.b;(async)")]
#[case::async_on_its_own_line("async\nb")]
#[case::words_as_names("get=1;set=2;of=3;static=4;let a=get")]
#[case::imports(
    "import a,{b as c,default as d}from'e';import*as f from'g';import('h');import.meta.i"
)]
#[case::exports("export{a as default,b as c};export*from'd';export*as e from'f'")]
#[case::import_attributes("import a from'b'with{type:'json'}")]
#[case::new_target("function b(){new.target}")]
#[case::comma_after_the_last("a({b,},[c,],d,)")]
#[case::spread("a(...b,{...c},[...d])")]
#[case::destructuring("var{a,b:{c},...d}=e,[f,,g=1]=h;for(const{i}of j){}")]
#[case::object_after_return("function b(){return{c:1}}")]
#[case::block_after_a_return_line("function b(){return\n{c:1}}")]
#[case::increments("a++\n++b\n--c")]
#[case::private_in("class A{#b;static c(d){return#b in d}}")]
#[case::using("{using a=b;await using c=d}")]
#[case::deferred_import("import defer*as a from'b';import source c from'd'")]
#[case::text_as_an_export("export{a as'b c'};import{'d e'as f}from'g'")]
#[case::keyword_as_an_export("export*as class from'a';export*as default from'b'")]
#[case::decrement_before_a_comparison("while(a-->0)b;a\n--b>c")]
#[case::loop_with_async_of("for(async of=>{};;){}for(async of/**/ of){}")]
#[case::loop_with_async_of_and_a_comment("for(async of/*=*/ /**/=>{};;){}")]
#[case::loop_over_of("for(let of of a){}")]
#[case::function_with_a_label("a:function b(){}")]
#[case::function_after_a_condition("if(a)function b(){}else function c(){}")]
#[case::escaped_names("var \\u0061,\\u{62}c")]
#[case::other_alphabets("var é,变量,𠮷=1")]
#[case::other_spaces("a=\u{a0}1;\u{feff}\u{3000}b")]
fn other_syntax_is_followed(#[case] before: &str) {
    let source = format!("{before}\n;a.last=()=>1");
    let functions = found(&source).unwrap_or_else(|| panic!("refused {source}"));
    assert_eq!(name(functions.last().unwrap()), "a.last");
}

#[rstest]
#[case::unfinished_function("function f(){")]
#[case::unfinished_parameters("function f(")]
#[case::unfinished_text("function f(){}'")]
#[case::text_with_a_line_break("function f(){}'\n'")]
#[case::unfinished_template("function f(){}`${a")]
#[case::unfinished_regex("function f(){}/a")]
#[case::unfinished_comment("function f(){}/*")]
#[case::unfinished_escape("function f(){}\\u{")]
#[case::one_bracket_too_many("function f(){}}")]
#[case::another_bracket("function f(){(]}")]
#[case::markup("<!doctype html><p>it's</p>")]
#[case::json_error(r#"function f(){}{"a":@}"#)]
#[case::no_body("function f()1")]
#[case::arrow_without_parameters("1=>2")]
fn what_cannot_be_followed_is_refused(#[case] source: &str) {
    assert_eq!(found(source), None);
}

#[test]
fn nesting_has_a_limit() {
    let nested = |levels: usize| format!("{}1{}", "[".repeat(levels), "]".repeat(levels));
    assert!(found(&nested(400)).is_some());
    assert!(found(&nested(1_000_000)).is_none());
}

/// Browsers and source maps count from the first character of the code.
#[rstest]
#[case::byte_order_mark("\u{feff}function f(){}", (0, 0), (0, 14))]
#[case::hashbang("#!/usr/bin/env node }\nfunction f(){}", (1, 0), (1, 14))]
#[case::utf_16("'\u{1f600}\u{e9}';function f(){}", (0, 6), (0, 20))]
#[case::line_breaks("1\r\n2\r3\u{2028}4\u{2029}5\n;function f(){}", (5, 1), (5, 15))]
#[case::line_breaks_in_a_template("`\n\r\n`;function f(){}", (2, 2), (2, 16))]
#[case::line_breaks_in_a_comment("/*\n\n*/function f(){}", (2, 2), (2, 16))]
fn positions_are_those_of_a_browser(
    #[case] source: &str,
    #[case] start: (u32, u32),
    #[case] end: (u32, u32),
) {
    let functions = found(source).unwrap();
    let position = |(line, column)| Position { line, column };
    assert_eq!(functions.len(), 1);
    assert_eq!(functions[0].start, position(start));
    assert_eq!(functions[0].end, position(end));
}

#[test]
fn the_functions_stop_when_they_are_too_many() {
    let mut calls = 0;
    let end = find_functions("()=>1;()=>2;()=>3", &mut |_| {
        calls += 1;
        (calls < 2).then_some(())
    });
    assert_eq!((end, calls), (None, 2));
}

/// Broken files are refused or read some other way, and never panic. Whatever
/// is found is inside the file and properly nested.
#[test]
fn a_damaged_file_never_panics() {
    const DAMAGE: [&str; 24] = [
        "",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        "`",
        "${",
        "=>",
        "=",
        "/",
        "\\",
        "'",
        "\n",
        ":",
        "?",
        "#",
        "\u{1f600}",
        "\u{2028}",
        "class ",
        "function",
        "\\u{",
        "/*",
    ];
    let source = format!(
        "{SHOP_BUNDLE}class A extends B{{#a=1;static async*b(){{}}get[c](){{return`${{d}}`}}}}"
    );
    let mut followed = 0;
    for (at, char) in source.char_indices() {
        for damage in DAMAGE {
            let damaged = [&source[..at], damage, &source[at + char.len_utf8()..]].concat();
            check_nesting(&damaged, &mut followed);
        }
        check_nesting(&source[..at], &mut followed);
        check_nesting(&source[at..], &mut followed);
    }
    assert!(followed > 1000, "only {followed} could be followed");
}

fn check_nesting(source: &str, followed: &mut usize) {
    let Some(functions) = found(source) else {
        return;
    };
    *followed += 1;
    let mut around: Vec<Position> = Vec::new();
    for function in functions {
        assert!(function.start < function.end, "{source}");
        while around.pop_if(|end| *end <= function.start).is_some() {}
        if let Some(end) = around.last() {
            assert!(function.end <= *end, "{source}");
        }
        around.push(function.end);
    }
}
