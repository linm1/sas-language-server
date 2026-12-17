proc cas;
  table.tableInfo result=S caslib="&lib" table="t";
  simple.summary / table={name="ratings" where="_n_ > 10"}, inputs={"a", "b"};
  recommend.recomAls /
      tableU="ratings_by_user"
      casOutU={name="als_u" replace=true}
      maxIter=20;
  action addCaslib caslib="x" path="/data";
  n = r.RecordCount[1, 'N'];
  u = r.Distinct.where(Column eq 'UserID')[1, 'NDistinct'];
  f = r['Result Set'][{1, 6, 11}, {'UserID'}];
  x.title = "Ratings for " || u;
  print h['BinDetails'][, {'BinLowerBnd', 'Percent'}];
  function one(u);
    if (u > 1) then return u;
    else return 0;
  end;
  do i = 1 to dim(users);
    print one(users[i]);
  end;
  do k over r;
    describe k;
  end;
  saveresult r dataout=work.out;
  * a comment statement;
  loadactionset "recommend";
run;
quit;
