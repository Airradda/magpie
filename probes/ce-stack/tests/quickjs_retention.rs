use rquickjs::{Context, Function, Object, Persistent, Runtime};

#[test]
fn retained_function_and_object_keep_identity_in_one_plugin_context() {
    let runtime = Runtime::new().expect("create QuickJS runtime");
    let context = Context::full(&runtime).expect("create QuickJS context");

    let (retained_object, retained_function) = context
        .with(|ctx| {
            let object: Object<'_> = ctx.eval(
                "(() => { const state = { calls: 0 }; state.add = (same, value) => {
                    if (same !== state) throw new Error('object identity lost');
                    state.calls += value; return state.calls;
                }; return state; })()",
            )?;
            let function: Function<'_> = object.get("add")?;
            Ok::<_, rquickjs::Error>((
                Persistent::save(&ctx, object),
                Persistent::save(&ctx, function),
            ))
        })
        .expect("retain values before leaving the host entry");

    for (increment, expected) in [(2, 2), (5, 7)] {
        runtime.run_gc();
        context
            .with(|ctx| {
                let object = retained_object.clone().restore(&ctx)?;
                let function = retained_function.clone().restore(&ctx)?;
                assert_eq!(
                    function.call::<_, i32>((object.clone(), increment))?,
                    expected
                );
                assert_eq!(object.get::<_, i32>("calls")?, expected);
                Ok::<_, rquickjs::Error>(())
            })
            .expect("restore values on a later host entry after garbage collection");
    }
}
