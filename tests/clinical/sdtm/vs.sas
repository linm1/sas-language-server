/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/vs.sas
* Purpose  : SDTM VS, one record per test transposed from the CRF layout
* Input    : raw.vitals sdtm.dm
* Output   : sdtm.vs
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_util.sas";

proc sort data=raw.vitals out=vs0;
  by subjid visitnum vsdtc;
run;

data vslong;
  length vstestcd $8 vstest $40 vsorresu $10 vsorres $20;
  set vs0;
  array res{6} sysbp diabp pulse temp weight height;
  array cds{6} $8 _temporary_ ("SYSBP" "DIABP" "PULSE" "TEMP" "WEIGHT" "HEIGHT");
  array nms{6} $40 _temporary_ ("Systolic Blood Pressure" "Diastolic Blood Pressure"
                                "Pulse Rate" "Temperature" "Weight" "Height");
  array uns{6} $10 _temporary_ ("mmHg" "mmHg" "beats/min" "C" "kg" "cm");
  do i = 1 to dim(res);
    if not missing(res{i}) then do;
      vstestcd = cds{i};
      vstest   = nms{i};
      vsorresu = uns{i};
      vsorres  = strip(put(res{i}, best12.));
      vsstresn = res{i};
      output;
    end;
  end;
  keep subjid visitnum visit vsdtc vstestcd vstest vsorres vsorresu vsstresn;
run;

proc sort data=sdtm.dm out=dmkey(keep=subjid usubjid rfstdtc);
  by subjid;
run;

data vs1;
  length studyid $12 domain $2 vsstresc $20 vsstresu $10 vsblfl $1;
  merge vslong(in=a) dmkey(in=b);
  by subjid;
  if a and b;
  studyid  = "&studyid";
  domain   = "VS";
  vsstresc = vsorres;
  vsstresu = vsorresu;
  %m_dtc2dt(dtc=vsdtc, dt=vsdt);
  %m_dtc2dt(dtc=rfstdtc, dt=rfstdt);
  if n(vsdt, rfstdt) = 2 then vsdy = vsdt - rfstdt + (vsdt >= rfstdt);
  drop vsdt rfstdt;
run;

/* Flag the last value on or before first dose as baseline */
proc sort data=vs1;
  by usubjid vstestcd vsdtc;
run;

proc sql;
  create table vsbase as
    select usubjid, vstestcd, max(vsdtc) as basedtc
    from vs1
    where substr(vsdtc, 1, 10) <= rfstdtc
    group by usubjid, vstestcd
    order by usubjid, vstestcd;
quit;

data vs2;
  merge vs1(in=a) vsbase(in=b);
  by usubjid vstestcd;
  if a;
  if b and vsdtc = basedtc then vsblfl = "Y";
  drop basedtc rfstdtc;
run;

proc sort data=vs2;
  by usubjid vstestcd visitnum vsdtc;
run;

data sdtm.vs(label="Vital Signs");
  set vs2;
  by usubjid vstestcd;
  retain vsseq;
  if first.usubjid then vsseq = 0;
  vsseq + 1;
  keep studyid domain usubjid vsseq vstestcd vstest vsorres vsorresu vsstresc vsstresn
       vsstresu vsblfl visitnum visit vsdtc vsdy;
run;

%m_nobs(data=sdtm.vs, mvar=nvs);
%put NOTE: VS has &nvs records.;
%m_dropwork(list=vs0 vslong vs1 vs2 vsbase);
