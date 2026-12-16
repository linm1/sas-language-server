/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_ae_soc_pt.sas
* Purpose  : Table 14.3.1 TEAEs by system organ class and preferred term
* Input    : adam.adsl adam.adae
* Output   : t_14_3_1.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_count.sas";

%m_count(data=adam.adsl, mvar=n1, where=%str(saffl = "Y" and trt01an = 1));
%m_count(data=adam.adsl, mvar=n2, where=%str(saffl = "Y" and trt01an = 2));
%m_count(data=adam.adsl, mvar=n3, where=%str(saffl = "Y" and trt01an = 3));

data teae;
  set adam.adae;
  where trtemfl = "Y" and saffl = "Y";
  length soc pt $100;
  soc = coalescec(aebodsys, "UNCODED");
  pt  = coalescec(aedecod, "UNCODED");
run;

/* Subject counts at the three levels */
proc sql noprint;
  create table c_any as
    select trt01an, count(distinct usubjid) as nsubj
    from teae
    group by trt01an;

  create table c_soc as
    select soc, trt01an, count(distinct usubjid) as nsubj
    from teae
    group by soc, trt01an;

  create table c_pt as
    select soc, pt, trt01an, count(distinct usubjid) as nsubj
    from teae
    group by soc, pt, trt01an;

  select count(distinct soc), count(distinct pt)
    into :nsoc trimmed, :npt trimmed
    from teae;
quit;

data counts;
  length soc pt $100;
  set c_any(in=a) c_soc(in=b) c_pt(in=c);
  if a then do;
    soc   = "Any treatment emergent adverse event";
    pt    = " ";
    level = 0;
  end;
  else if b then level = 1;
  else level = 2;
run;

data counts;
  set counts;
  length cell $20;
  array big{3} _temporary_ (&n1 &n2 &n3);
  if big{trt01an} > 0 then
    cell = catx(" ", put(nsubj, 4.), cats("(", put(100 * nsubj / big{trt01an}, 5.1), ")"));
run;

proc sort data=counts;
  by level soc pt trt01an;
run;

proc transpose data=counts out=wide(drop=_name_) prefix=trt;
  by level soc pt;
  id trt01an;
  var cell;
run;

/* Order SOC and PT by descending frequency in the high dose arm */
proc sql;
  create table ordered as
    select w.level, w.soc, w.pt, w.trt1, w.trt2, w.trt3,
           case when w.level = 0 then 9999 else coalesce(s.nsubj, 0) end as socn,
           coalesce(p.nsubj, 0) as ptn
    from wide as w
         left join c_soc(where=(trt01an = 3)) as s
         on w.soc = s.soc
         left join c_pt(where=(trt01an = 3)) as p
         on w.soc = p.soc and w.pt = p.pt
    order by socn desc, w.soc, w.level, ptn desc, w.pt;
quit;

data final;
  set ordered;
  by descending socn soc;
  length term $120;
  array t{3} $20 trt1-trt3;
  do i = 1 to 3;
    if t{i} = " " then t{i} = "   0";
  end;
  if level in (0, 1) then term = soc;
  else term = "^{nbspace 4}" || strip(pt);
  retain page 1 nline 0;
  nline + 1;
  if nline > 20 and first.soc then do;
    page + 1;
    nline = 1;
  end;
  seq = _n_;
  drop i nline;
run;

ods escapechar = "^";
ods rtf file="&outpath/t_14_3_1.rtf" style=journal;

title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
title2 j=c "Table 14.3.1 Treatment Emergent Adverse Events by SOC and PT";
title3 j=c "Safety Population (&nsoc system organ classes, &npt preferred terms)";
footnote1 j=l "A subject is counted once per system organ class and once per preferred term.";

proc report data=final nowd split="|"
     style(report)={width=100%}
     style(column)={asis=on};
  column page seq term trt1 trt2 trt3;
  define page / order order=internal noprint;
  define seq  / order order=internal noprint;
  define term / display "System Organ Class|  Preferred Term" style(column)={cellwidth=40%};
  define trt1 / display "&trt1|(N=&n1)|n (%)";
  define trt2 / display "&trt2|(N=&n2)|n (%)";
  define trt3 / display "&trt3|(N=&n3)|n (%)";

  break after page / page;
run;

ods rtf close;
title;
footnote;
