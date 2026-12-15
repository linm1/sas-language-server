/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/adtte.sas
* Purpose  : ADaM ADTTE: overall survival and time to first related TEAE
* Input    : adam.adsl adam.adae sdtm.ds
* Output   : adam.adtte
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_assert.sas";

proc sql;
  create table lastdt as
    select usubjid, max(input(substr(dsstdtc, 1, 10), ?? yymmdd10.)) as lstalvdt format=date9.
    from sdtm.ds
    group by usubjid
    order by usubjid;

  create table firstae as
    select usubjid, min(astdt) as aedt format=date9.
    from adam.adae
    where trtemfl = "Y" and relgr1 = 1 and astdt is not missing
    group by usubjid
    order by usubjid;
quit;

proc sort data=adam.adsl out=adsl(keep=studyid usubjid trt01p trt01pn trt01a trt01an
                                  randdt trtsdt trtedt dthdt ittfl saffl agegr1 sex);
  by usubjid;
run;

data os(keep=studyid usubjid paramcd param paramn startdt adt aval cnsr evntdesc
             trt01p trt01pn trt01a trt01an ittfl saffl agegr1 sex)
     ttae(keep=studyid usubjid paramcd param paramn startdt adt aval cnsr evntdesc
               trt01p trt01pn trt01a trt01an ittfl saffl agegr1 sex);
  length paramcd $8 param $60 evntdesc $60;
  merge adsl(in=a) lastdt firstae;
  by usubjid;
  if a;

  /* Overall survival from randomisation */
  paramcd = "OS";
  param   = "Overall Survival (days)";
  paramn  = 1;
  startdt = randdt;
  if not missing(dthdt) and dthdt <= &cutdt then do;
    adt      = dthdt;
    cnsr     = 0;
    evntdesc = "Death";
  end;
  else do;
    adt      = min(lstalvdt, &cutdt);
    cnsr     = 1;
    evntdesc = "Censored at last date known alive";
  end;
  if not missing(startdt) then aval = adt - startdt + 1;
  output os;

  /* Time to first related treatment emergent adverse event */
  if saffl = "Y" then do;
    paramcd = "TTRAE";
    param   = "Time to First Related TEAE (days)";
    paramn  = 2;
    startdt = trtsdt;
    if not missing(aedt) then do;
      adt      = aedt;
      cnsr     = 0;
      evntdesc = "Related treatment emergent adverse event";
    end;
    else do;
      adt      = min(trtedt + 30, &cutdt);
      cnsr     = 1;
      evntdesc = "Censored at end of safety follow-up";
    end;
    aval = adt - startdt + 1;
    output ttae;
  end;
  format startdt adt date9.;
run;

data adtte0;
  set os ttae;
run;

proc sort data=adtte0 out=adam.adtte(label="Time-to-Event Analysis Dataset");
  by usubjid paramn;
run;

%m_assert_unique(data=adam.adtte, by=usubjid paramcd, label=ADTTE);

proc freq data=adam.adtte noprint;
  tables paramcd * cnsr / out=cnsrchk(drop=percent);
run;

data _null_;
  set cnsrchk;
  where cnsr = 0;
  call symputx(cats("nevent_", paramcd), count);
run;

%put NOTE: OS events: &nevent_os;
